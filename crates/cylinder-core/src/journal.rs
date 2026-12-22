//! The durable effect journal.
//!
//! Cordis effects die with the process. Here a *durable fiber* (for cylinder, a grant) outlives
//! the process that opened it, and every resource it acquires is journaled so that any later
//! process can undo it, in reverse order, through a registered compensator.
//!
//! Each effect is journaled in two phases: [`Journal::intent`] before the side effect starts
//! (the call fails, and the caller must not act, if the row cannot be written) and
//! [`Journal::commit`] with the side effect's handle afterwards. Ending a process, dropping a
//! handle or unloading the plugin that registered a compensator never disposes anything; only
//! [`Journal::dispose_fiber`] (explicit end or rollback) and [`Journal::gc`] (expiry, crash
//! recovery) do.
//!
//! Rows are data, never instructions: payloads are typed and versioned per kind, every string in
//! them is checked by [`check_untrusted`], and with a [`RowAuthenticator`] every row carries a tag
//! that must verify. A compensator receives the validated payload, the commit handle, the
//! fiber's record and the host's fixed [`Roots`] - it derives targets from the last two.

use std::collections::{BTreeMap, HashMap};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use hmac::{Hmac, KeyInit, Mac};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use crate::audit;
use crate::effect::Disposer;
use crate::error::{BoxError, Error, Result};
use crate::path::{Refusal, Roots, check_untrusted};
use crate::plugin::Service;
use crate::runtime::Ctx;
use crate::store::{Cause, Store, now_ms};

/// A kind of durable effect: its payload and handle types and their version.
pub trait EffectKind: Send + Sync + 'static {
    /// The kind name, such as `github.revoke-installation-token`.
    const KIND: &'static str;
    /// The current payload version. Bump it when the payload shape changes.
    const VERSION: u32;
    /// What the intent row records. Use `#[serde(deny_unknown_fields)]` and never a path.
    type Payload: Serialize + DeserializeOwned + Send + 'static;
    /// What the commit attaches (for example a token reference).
    type Handle: Serialize + DeserializeOwned + Send + 'static;

    /// Converts a payload written by an older version `from` to the current shape.
    ///
    /// # Errors
    ///
    /// By default every older version is refused.
    fn upgrade(from: u32, payload: serde_json::Value) -> Result<serde_json::Value, String> {
        let _ = payload;
        Err(format!("no upgrade from version {from}"))
    }
}

/// A durable fiber's stored record.
#[derive(Debug, Clone, PartialEq)]
pub struct FiberRecord {
    /// The fiber id.
    pub id: String,
    /// The fiber kind (for cylinder, `grant`).
    pub kind: String,
    /// The host's record (for cylinder, the grant record).
    pub record: serde_json::Value,
    /// Unix milliseconds after which `gc` disposes it.
    pub expires_at: Option<i64>,
}

/// What a compensator receives.
#[derive(Debug)]
pub struct Compensation<K: EffectKind> {
    /// The effect's row id.
    pub effect_id: i64,
    /// The durable fiber the effect belongs to.
    pub fiber: FiberRecord,
    /// The host's fixed roots.
    pub roots: Roots,
    /// The validated payload.
    pub payload: K::Payload,
    /// The commit handle; `None` when the writer crashed before committing.
    pub handle: Option<K::Handle>,
}

/// Checks a dynamic kind's payload; returns why it is refused.
pub type PayloadCheck = Arc<dyn Fn(&serde_json::Value) -> Result<(), String> + Send + Sync>;

/// A durable-effect kind known only by name at run time, such as one a protocol plugin declares
/// in its manifest. Payloads must pass `validate` (on write and before compensation) and
/// [`check_untrusted`]; rows of another version are refused.
#[derive(Clone)]
pub struct DynamicKind {
    /// The kind name.
    pub kind: String,
    /// The payload version.
    pub version: u32,
    /// The payload check.
    pub validate: PayloadCheck,
}

impl std::fmt::Debug for DynamicKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DynamicKind")
            .field("kind", &self.kind)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// What a dynamic compensator receives: as [`Compensation`], with JSON payload and handle.
#[derive(Debug, Clone)]
pub struct DynCompensation {
    /// The effect kind.
    pub kind: String,
    /// The effect's row id.
    pub effect_id: i64,
    /// The durable fiber the effect belongs to.
    pub fiber: FiberRecord,
    /// The host's fixed roots.
    pub roots: Roots,
    /// The payload version.
    pub version: u32,
    /// The validated payload.
    pub payload: serde_json::Value,
    /// The commit handle; `None` when the writer crashed before committing.
    pub handle: Option<serde_json::Value>,
}

/// Authenticates journal rows with a key the host keeps away from untrusted writers.
pub trait RowAuthenticator: Send + Sync {
    /// The tag of `data`.
    fn tag(&self, data: &[u8]) -> Vec<u8>;
    /// Whether `tag` is the tag of `data`.
    fn verify(&self, data: &[u8], tag: &[u8]) -> bool;
}

/// HMAC-SHA256 row authentication.
pub struct HmacSha256 {
    key: Vec<u8>,
}

impl HmacSha256 {
    /// An authenticator with `key`.
    #[must_use]
    pub fn new(key: &[u8]) -> Self {
        Self { key: key.to_vec() }
    }

    fn mac(&self) -> Hmac<Sha256> {
        <Hmac<Sha256> as KeyInit>::new_from_slice(&self.key).expect("HMAC accepts any key length")
    }
}

impl RowAuthenticator for HmacSha256 {
    fn tag(&self, data: &[u8]) -> Vec<u8> {
        let mut mac = self.mac();
        mac.update(data);
        mac.finalize().into_bytes().to_vec()
    }

    fn verify(&self, data: &[u8], tag: &[u8]) -> bool {
        let mut mac = self.mac();
        mac.update(data);
        mac.verify_slice(tag).is_ok()
    }
}

/// Lease lengths.
#[derive(Debug, Clone, Copy)]
pub struct JournalOptions {
    /// How long an intent may stay uncommitted before `gc` treats its writer as crashed.
    pub intent_lease: Duration,
    /// How long a disposal claim lasts before another process may take over.
    pub claim_lease: Duration,
}

impl Default for JournalOptions {
    fn default() -> Self {
        Self {
            intent_lease: Duration::from_mins(15),
            claim_lease: Duration::from_mins(5),
        }
    }
}

/// An uncommitted intent. Commit it after the side effect, or abandon it if nothing happened.
#[derive(Debug)]
#[must_use = "commit or abandon the intent"]
pub struct Intent {
    /// The effect's row id.
    pub id: i64,
    /// The fiber it belongs to.
    pub fiber: String,
}

/// The outcome of disposing one fiber.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DisposeReport {
    /// The fiber.
    pub fiber: String,
    /// Effects compensated now.
    pub disposed: usize,
    /// Effects whose compensator failed (retryable).
    pub failed: usize,
    /// Rows refused as untrusted.
    pub refused: usize,
    /// Kinds of effects left open because no compensator is registered.
    pub missing: Vec<String>,
    /// Intents another live process has not committed yet.
    pub pending_intents: usize,
    /// Whether the fiber is now fully disposed.
    pub complete: bool,
    /// Another process holds the disposal claim.
    pub busy: bool,
}

/// The outcome of garbage collection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GcReport {
    /// Fibers disposed because they expired.
    pub expired: usize,
    /// Interrupted disposals resumed.
    pub resumed: usize,
    /// Crashed intents or interrupted effect disposals compensated.
    pub recovered: usize,
    /// Per-fiber details.
    pub fibers: Vec<DisposeReport>,
}

/// An effect row that diagnostics point at (never with its payload or handle).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EffectRef {
    /// Row id.
    pub id: i64,
    /// Fiber id.
    pub fiber: String,
    /// Kind.
    pub kind: String,
    /// State.
    pub state: String,
    /// Why it is listed.
    pub detail: Option<String>,
}

/// Journal and audit health.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct JournalReport {
    /// Fiber counts by state.
    pub fibers: BTreeMap<String, usize>,
    /// Effect counts by state.
    pub effects: BTreeMap<String, usize>,
    /// Live effects whose kind has no registered compensator.
    pub missing_compensators: Vec<EffectRef>,
    /// Rows refused or failing verification.
    pub refused: Vec<EffectRef>,
    /// Effects whose last compensation failed.
    pub failed: Vec<EffectRef>,
    /// Number of audit records, when the chain is intact.
    pub audit_records: Option<usize>,
    /// Where the audit chain breaks.
    pub audit_break: Option<String>,
}

impl JournalReport {
    /// Whether nothing needs attention.
    #[must_use]
    pub fn healthy(&self) -> bool {
        self.missing_compensators.is_empty()
            && self.refused.is_empty()
            && self.failed.is_empty()
            && self.audit_break.is_none()
    }
}

struct Prepared {
    future: BoxFuture<'static, Result<(), BoxError>>,
}

trait ErasedCompensator: Send + Sync {
    fn prepare(
        &self,
        effect_id: i64,
        fiber: FiberRecord,
        roots: Roots,
        version: u32,
        payload: serde_json::Value,
        handle: Option<serde_json::Value>,
    ) -> Result<Prepared, Refusal>;
}

type CompensateFn<K> =
    dyn Fn(Compensation<K>) -> BoxFuture<'static, Result<(), BoxError>> + Send + Sync;

struct Typed<K: EffectKind> {
    f: Arc<CompensateFn<K>>,
}

impl<K: EffectKind> ErasedCompensator for Typed<K> {
    fn prepare(
        &self,
        effect_id: i64,
        fiber: FiberRecord,
        roots: Roots,
        version: u32,
        payload: serde_json::Value,
        handle: Option<serde_json::Value>,
    ) -> Result<Prepared, Refusal> {
        let payload = validate_payload::<K>(version, payload)?;
        let handle =
            match handle {
                None => None,
                Some(h) => {
                    check_untrusted(&h)?;
                    Some(serde_json::from_value::<K::Handle>(h).map_err(|e| {
                        Refusal(format!("handle does not match `{}`: {e}", K::KIND))
                    })?)
                }
            };
        let future = (self.f)(Compensation {
            effect_id,
            fiber,
            roots,
            payload,
            handle,
        });
        Ok(Prepared { future })
    }
}

type DynCompensateFn =
    dyn Fn(DynCompensation) -> BoxFuture<'static, Result<(), BoxError>> + Send + Sync;

struct Dynamic {
    kind: DynamicKind,
    f: Arc<DynCompensateFn>,
}

impl ErasedCompensator for Dynamic {
    fn prepare(
        &self,
        effect_id: i64,
        fiber: FiberRecord,
        roots: Roots,
        version: u32,
        payload: serde_json::Value,
        handle: Option<serde_json::Value>,
    ) -> Result<Prepared, Refusal> {
        if version != self.kind.version {
            return Err(Refusal(format!(
                "payload version {version} is not `{}` version {}",
                self.kind.kind, self.kind.version
            )));
        }
        check_untrusted(&payload)?;
        (self.kind.validate)(&payload)
            .map_err(|e| Refusal(format!("payload does not match `{}`: {e}", self.kind.kind)))?;
        if let Some(h) = &handle {
            check_untrusted(h)?;
        }
        let future = (self.f)(DynCompensation {
            kind: self.kind.kind.clone(),
            effect_id,
            fiber,
            roots,
            version,
            payload,
            handle,
        });
        Ok(Prepared { future })
    }
}

fn validate_payload<K: EffectKind>(
    version: u32,
    mut payload: serde_json::Value,
) -> Result<K::Payload, Refusal> {
    if version > K::VERSION {
        return Err(Refusal(format!(
            "payload version {version} is newer than `{}` version {}",
            K::KIND,
            K::VERSION
        )));
    }
    if version < K::VERSION {
        payload = K::upgrade(version, payload).map_err(Refusal)?;
    }
    check_untrusted(&payload)?;
    serde_json::from_value::<K::Payload>(payload)
        .map_err(|e| Refusal(format!("payload does not match `{}`: {e}", K::KIND)))
}

#[derive(Debug, Clone)]
struct EffectRow {
    id: i64,
    fiber_id: String,
    kind: String,
    version: u32,
    payload: Option<String>,
    handle: Option<String>,
    state: String,
    owner: Option<String>,
    lease_until: Option<i64>,
    tag: Option<Vec<u8>>,
}

const EFFECT_COLUMNS: &str =
    "id, fiber_id, kind, version, payload, handle, state, owner, lease_until, tag";

fn effect_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<EffectRow> {
    Ok(EffectRow {
        id: r.get(0)?,
        fiber_id: r.get(1)?,
        kind: r.get(2)?,
        version: r.get(3)?,
        payload: r.get(4)?,
        handle: r.get(5)?,
        state: r.get(6)?,
        owner: r.get(7)?,
        lease_until: r.get(8)?,
        tag: r.get(9)?,
    })
}

fn effect_bytes(
    id: i64,
    fiber: &str,
    kind: &str,
    version: u32,
    payload: Option<&str>,
    handle: Option<&str>,
) -> Vec<u8> {
    serde_json::to_vec(&("effect", id, fiber, kind, version, payload, handle)).unwrap_or_default()
}

fn fiber_bytes(id: &str, kind: &str, record: &str, expires_at: Option<i64>) -> Vec<u8> {
    serde_json::to_vec(&("fiber", id, kind, record, expires_at)).unwrap_or_default()
}

fn ms(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique(prefix: &str) -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seed = format!("{}:{nanos}:{n}:{:p}", std::process::id(), &n);
    format!("{prefix}{}", &hex(&Sha256::digest(seed.as_bytes()))[..20])
}

const LIVE: &str = "('intent', 'open', 'disposing', 'failed')";
/// What keeps a fiber from being disposed: also the rows this version refused, because nobody
/// undid what they stand for. A version that understands them finishes the disposal.
const UNDONE: &str = "('intent', 'open', 'disposing', 'failed', 'refused')";

/// The durable effect journal.
pub struct Journal {
    store: Arc<Store>,
    compensators: Mutex<HashMap<String, Arc<dyn ErasedCompensator>>>,
    auth: Option<Arc<dyn RowAuthenticator>>,
    roots: Roots,
    options: JournalOptions,
    owner: String,
}

impl std::fmt::Debug for Journal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Journal")
            .field("owner", &self.owner)
            .field("authenticated", &self.auth.is_some())
            .finish_non_exhaustive()
    }
}

impl Service for Journal {
    const NAME: &'static str = "journal";
}

impl Journal {
    /// A journal over `store` with the host's fixed `roots`.
    #[must_use]
    pub fn new(store: Arc<Store>, roots: Roots) -> Self {
        Self {
            store,
            compensators: Mutex::new(HashMap::new()),
            auth: None,
            roots,
            options: JournalOptions::default(),
            owner: unique("p_"),
        }
    }

    /// Requires and writes row tags with `auth`.
    #[must_use]
    pub fn with_authenticator(mut self, auth: Arc<dyn RowAuthenticator>) -> Self {
        self.auth = Some(auth);
        self
    }

    /// Overrides lease lengths.
    #[must_use]
    pub fn with_options(mut self, options: JournalOptions) -> Self {
        self.options = options;
        self
    }

    /// The underlying store.
    #[must_use]
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    fn tag(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        self.auth.as_ref().map(|a| a.tag(bytes))
    }

    fn verify(&self, bytes: &[u8], tag: Option<&[u8]>) -> Result<(), Refusal> {
        match (&self.auth, tag) {
            (None, _) => Ok(()),
            (Some(auth), Some(tag)) if auth.verify(bytes, tag) => Ok(()),
            (Some(_), Some(_)) => Err(Refusal("row tag does not verify".to_owned())),
            (Some(_), None) => Err(Refusal("row has no authentication tag".to_owned())),
        }
    }

    fn compensators(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<String, Arc<dyn ErasedCompensator>>> {
        self.compensators
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Registers the compensator for kind `K` in this process. Returns the registration so it
    /// can be removed; removing it never touches journal rows.
    pub fn register<K, F, Fut>(&self, f: F)
    where
        K: EffectKind,
        F: Fn(Compensation<K>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), BoxError>> + Send + 'static,
    {
        self.insert::<K, F, Fut>(f);
    }

    fn insert<K, F, Fut>(&self, f: F) -> Arc<dyn ErasedCompensator>
    where
        K: EffectKind,
        F: Fn(Compensation<K>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), BoxError>> + Send + 'static,
    {
        let f: Arc<CompensateFn<K>> = Arc::new(move |c| Box::pin(f(c)));
        let erased: Arc<dyn ErasedCompensator> = Arc::new(Typed::<K> { f });
        self.compensators()
            .insert(K::KIND.to_owned(), erased.clone());
        erased
    }

    /// Registers the compensator for kind `K` as an effect of the plugin behind `ctx`:
    /// unloading that plugin removes the handler from this process and leaves every row open.
    pub fn compensator<K, F, Fut>(self: &Arc<Self>, ctx: &Ctx, f: F)
    where
        K: EffectKind,
        F: Fn(Compensation<K>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), BoxError>> + Send + 'static,
    {
        let erased = self.insert::<K, F, Fut>(f);
        let journal = self.clone();
        ctx.add_disposer(
            &format!("compensator {}", K::KIND),
            Disposer::sync(move || {
                let mut map = journal.compensators();
                if map.get(K::KIND).is_some_and(|c| Arc::ptr_eq(c, &erased)) {
                    map.remove(K::KIND);
                }
                Ok(())
            }),
        );
    }

    /// Registers a compensator for a dynamic kind as an effect of the plugin behind `ctx`, like
    /// [`Journal::compensator`].
    pub fn compensator_dynamic<F, Fut>(self: &Arc<Self>, ctx: &Ctx, kind: DynamicKind, f: F)
    where
        F: Fn(DynCompensation) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), BoxError>> + Send + 'static,
    {
        let name = kind.kind.clone();
        let f: Arc<DynCompensateFn> = Arc::new(move |c| Box::pin(f(c)));
        let erased: Arc<dyn ErasedCompensator> = Arc::new(Dynamic { kind, f });
        self.compensators().insert(name.clone(), erased.clone());
        let journal = self.clone();
        ctx.add_disposer(
            &format!("compensator {name}"),
            Disposer::sync(move || {
                let mut map = journal.compensators();
                if map.get(&name).is_some_and(|c| Arc::ptr_eq(c, &erased)) {
                    map.remove(&name);
                }
                Ok(())
            }),
        );
    }

    /// The number of live effects (intent, open, disposing or failed) per kind.
    ///
    /// # Errors
    ///
    /// A database error.
    pub fn live_by_kind(&self) -> Result<BTreeMap<String, usize>> {
        self.store.read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT kind, COUNT(*) FROM effects WHERE state IN {LIVE} GROUP BY kind"
            ))?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            let mut out = BTreeMap::new();
            for row in rows {
                let (kind, n) = row?;
                out.insert(kind, usize::try_from(n).unwrap_or(0));
            }
            Ok(out)
        })
    }

    /// Whether a compensator for `kind` is registered in this process.
    #[must_use]
    pub fn has_compensator(&self, kind: &str) -> bool {
        self.compensators().contains_key(kind)
    }

    /// Opens a durable fiber.
    ///
    /// # Errors
    ///
    /// A refused record or a database (or audit) error.
    pub fn open_fiber(
        &self,
        cause: &Cause,
        kind: &str,
        record: &serde_json::Value,
        expires_at: Option<i64>,
    ) -> Result<String> {
        check_untrusted(record)
            .map_err(|r| Error::Journal(format!("fiber record refused: {r}")))?;
        let id = unique("f_");
        let text = serde_json::to_string(record).map_err(|e| Error::Journal(e.to_string()))?;
        let tag = self.tag(&fiber_bytes(&id, kind, &text, expires_at));
        self.store.write(|tx| {
            tx.conn().execute(
                "INSERT INTO fibers (id, kind, record, state, expires_at, created_at, tag)
                 VALUES (?1, ?2, ?3, 'active', ?4, ?5, ?6)",
                params![id, kind, text, expires_at, now_ms(), tag],
            )?;
            tx.audit(
                cause,
                "journal.fiber.open",
                &id,
                &serde_json::json!({ "kind": kind, "expires_at": expires_at }),
            )
        })?;
        Ok(id)
    }

    /// Changes a fiber's expiry (for a sliding lifetime).
    ///
    /// # Errors
    ///
    /// A missing or inactive fiber, or a database error.
    pub fn set_expiry(&self, cause: &Cause, fiber: &str, expires_at: Option<i64>) -> Result<()> {
        let row = self.load_fiber(fiber)?;
        let text = serde_json::to_string(&row.record).map_err(|e| Error::Journal(e.to_string()))?;
        let tag = self.tag(&fiber_bytes(fiber, &row.kind, &text, expires_at));
        self.store.write(|tx| {
            let n = tx.conn().execute(
                "UPDATE fibers SET expires_at = ?1, tag = ?2 WHERE id = ?3 AND state = 'active'",
                params![expires_at, tag, fiber],
            )?;
            if n == 0 {
                return Err(Error::Journal(format!("fiber `{fiber}` is not active")));
            }
            tx.audit(
                cause,
                "journal.fiber.expiry",
                fiber,
                &serde_json::json!({ "expires_at": expires_at }),
            )
        })
    }

    /// The stored record of a fiber, verified.
    ///
    /// # Errors
    ///
    /// A missing fiber, a refused row or a database error.
    pub fn fiber(&self, id: &str) -> Result<FiberRecord> {
        self.load_fiber(id)
    }

    /// The state of a fiber (`active`, `disposing`, `disposed`), if it exists.
    ///
    /// # Errors
    ///
    /// A database error.
    pub fn fiber_state(&self, id: &str) -> Result<Option<String>> {
        self.store.read(|conn| {
            Ok(conn
                .query_row("SELECT state FROM fibers WHERE id = ?1", [id], |r| r.get(0))
                .optional()?)
        })
    }

    fn load_fiber(&self, id: &str) -> Result<FiberRecord> {
        type Row = (String, String, Option<i64>, Option<Vec<u8>>);
        let row: Option<Row> = self.store.read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT kind, record, expires_at, tag FROM fibers WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?)
        })?;
        let (kind, text, expires_at, tag) =
            row.ok_or_else(|| Error::Journal(format!("no fiber `{id}`")))?;
        let refused = |r: Refusal| Error::Journal(format!("fiber `{id}` refused: {r}"));
        self.verify(&fiber_bytes(id, &kind, &text, expires_at), tag.as_deref())
            .map_err(refused)?;
        let record: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| refused(Refusal(format!("record is not JSON: {e}"))))?;
        check_untrusted(&record).map_err(refused)?;
        Ok(FiberRecord {
            id: id.to_owned(),
            kind,
            record,
            expires_at,
        })
    }

    /// Phase one: journals the intent of an effect of kind `K` before its side effect starts.
    ///
    /// # Errors
    ///
    /// A refused payload, an inactive fiber or a database (or audit) error. The caller must not
    /// perform the side effect then.
    pub fn intent<K: EffectKind>(
        &self,
        cause: &Cause,
        fiber: &str,
        label: &str,
        payload: &K::Payload,
    ) -> Result<Intent> {
        let value = serde_json::to_value(payload).map_err(|e| Error::Journal(e.to_string()))?;
        self.intent_raw(cause, fiber, K::KIND, K::VERSION, label, &value)
    }

    /// Phase one for a kind known only by name (a protocol plugin's declared kind): the payload
    /// must pass the kind's field check.
    ///
    /// # Errors
    ///
    /// As [`Journal::intent`], plus a payload the kind's check refuses.
    pub fn intent_dynamic(
        &self,
        cause: &Cause,
        fiber: &str,
        kind: &DynamicKind,
        label: &str,
        payload: &serde_json::Value,
    ) -> Result<Intent> {
        (kind.validate)(payload)
            .map_err(|r| Error::Journal(format!("payload refused for `{}`: {r}", kind.kind)))?;
        self.intent_raw(cause, fiber, &kind.kind, kind.version, label, payload)
    }

    fn intent_raw(
        &self,
        cause: &Cause,
        fiber: &str,
        kind: &str,
        version: u32,
        label: &str,
        value: &serde_json::Value,
    ) -> Result<Intent> {
        check_untrusted(value).map_err(|r| Error::Journal(format!("payload refused: {r}")))?;
        let text = value.to_string();
        let lease = now_ms() + ms(self.options.intent_lease);
        let id = self.store.write(|tx| {
            let state: Option<String> = tx
                .conn()
                .query_row("SELECT state FROM fibers WHERE id = ?1", [fiber], |r| {
                    r.get(0)
                })
                .optional()?;
            if state.as_deref() != Some("active") {
                return Err(Error::Journal(format!("fiber `{fiber}` is not active")));
            }
            tx.conn().execute(
                "INSERT INTO effects (fiber_id, kind, version, label, payload, state, owner,
                                      lease_until, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'intent', ?6, ?7, ?8)",
                params![
                    fiber,
                    kind,
                    version,
                    label,
                    text,
                    self.owner,
                    lease,
                    now_ms()
                ],
            )?;
            let id = tx.conn().last_insert_rowid();
            let tag = self.tag(&effect_bytes(id, fiber, kind, version, Some(&text), None));
            tx.conn().execute(
                "UPDATE effects SET tag = ?1 WHERE id = ?2",
                params![tag, id],
            )?;
            tx.audit(
                cause,
                "journal.intent",
                fiber,
                &serde_json::json!({ "effect": id, "kind": kind, "label": label }),
            )?;
            Ok(id)
        })?;
        Ok(Intent {
            id,
            fiber: fiber.to_owned(),
        })
    }

    /// Phase two: attaches the side effect's handle and marks the effect open.
    ///
    /// # Errors
    ///
    /// A refused handle, a lost lease (garbage collection already compensated the intent; the
    /// caller must undo its side effect itself) or a database error.
    pub fn commit<K: EffectKind>(
        &self,
        cause: &Cause,
        intent: Intent,
        handle: &K::Handle,
    ) -> Result<()> {
        let value = serde_json::to_value(handle).map_err(|e| Error::Journal(e.to_string()))?;
        self.commit_raw(cause, intent, K::KIND, &value)
    }

    /// Phase two for a kind known only by name.
    ///
    /// # Errors
    ///
    /// As [`Journal::commit`].
    pub fn commit_dynamic(
        &self,
        cause: &Cause,
        intent: Intent,
        kind: &str,
        handle: &serde_json::Value,
    ) -> Result<()> {
        self.commit_raw(cause, intent, kind, handle)
    }

    fn commit_raw(
        &self,
        cause: &Cause,
        intent: Intent,
        kind: &str,
        value: &serde_json::Value,
    ) -> Result<()> {
        let intent = &{ intent };
        check_untrusted(value).map_err(|r| Error::Journal(format!("handle refused: {r}")))?;
        let text = value.to_string();
        self.store.write(|tx| {
            let payload = tx
                .conn()
                .query_row(
                    "SELECT payload, version FROM effects
                     WHERE id = ?1 AND state = 'intent' AND owner = ?2 AND kind = ?3",
                    params![intent.id, self.owner, kind],
                    |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, u32>(1)?)),
                )
                .optional()?
                .and_then(|(p, v)| p.map(|p| (p, v)));
            let Some((payload, version)) = payload else {
                return Err(Error::Journal(format!(
                    "intent {} is no longer held by this process",
                    intent.id
                )));
            };
            let tag = self.tag(&effect_bytes(
                intent.id,
                &intent.fiber,
                kind,
                version,
                Some(&payload),
                Some(&text),
            ));
            tx.conn().execute(
                "UPDATE effects SET state = 'open', handle = ?1, owner = NULL, lease_until = NULL,
                                    tag = ?2
                 WHERE id = ?3",
                params![text, tag, intent.id],
            )?;
            tx.audit(
                cause,
                "journal.commit",
                &intent.fiber,
                &serde_json::json!({ "effect": intent.id, "kind": kind }),
            )
        })
    }

    /// Withdraws an intent whose side effect certainly did not happen.
    ///
    /// # Errors
    ///
    /// A lost lease or a database error.
    pub fn abandon(&self, cause: &Cause, intent: Intent) -> Result<()> {
        let intent = &{ intent };
        self.store.write(|tx| {
            let n = tx.conn().execute(
                "UPDATE effects SET state = 'disposed', payload = NULL, handle = NULL, owner = NULL,
                                    lease_until = NULL
                 WHERE id = ?1 AND state = 'intent' AND owner = ?2",
                params![intent.id, self.owner],
            )?;
            if n == 0 {
                return Err(Error::Journal(format!(
                    "intent {} is no longer held by this process",
                    intent.id
                )));
            }
            tx.audit(
                cause,
                "journal.abandon",
                &intent.fiber,
                &serde_json::json!({ "effect": intent.id }),
            )
        })
    }

    /// Extends the lease of an intent whose side effect takes long.
    ///
    /// # Errors
    ///
    /// A lost lease or a database error.
    pub fn renew(&self, intent: &Intent) -> Result<()> {
        let lease = now_ms() + ms(self.options.intent_lease);
        self.store.write(|tx| {
            let n = tx.conn().execute(
                "UPDATE effects SET lease_until = ?1 WHERE id = ?2 AND state = 'intent' AND owner = ?3",
                params![lease, intent.id, self.owner],
            )?;
            if n == 0 {
                return Err(Error::Journal(format!(
                    "intent {} is no longer held by this process",
                    intent.id
                )));
            }
            Ok(())
        })
    }

    /// Disposes a fiber: compensates its effects in reverse order, one at a time.
    ///
    /// # Errors
    ///
    /// A missing fiber or a database error. Compensator failures are reported, not returned.
    pub async fn dispose_fiber(&self, cause: &Cause, fiber: &str) -> Result<DisposeReport> {
        let now = now_ms();
        let claimed = self.store.write(|tx| {
            let n = tx.conn().execute(
                "UPDATE fibers SET state = 'disposing', owner = ?1, lease_until = ?2
                 WHERE id = ?3 AND (state = 'active'
                    OR (state = 'disposing' AND (lease_until IS NULL OR lease_until <= ?4)))",
                params![self.owner, now + ms(self.options.claim_lease), fiber, now],
            )?;
            if n == 1 {
                tx.audit(
                    cause,
                    "journal.fiber.dispose",
                    fiber,
                    &serde_json::json!({}),
                )?;
            }
            Ok(n == 1)
        })?;
        let mut report = DisposeReport {
            fiber: fiber.to_owned(),
            ..DisposeReport::default()
        };
        if !claimed {
            match self.fiber_state(fiber)?.as_deref() {
                None => return Err(Error::Journal(format!("no fiber `{fiber}`"))),
                Some("disposed") => report.complete = true,
                Some(_) => report.busy = true,
            }
            return Ok(report);
        }
        let record = match self.load_fiber(fiber) {
            Ok(record) => record,
            Err(e) => {
                // An untrusted fiber row gets no compensation; release it for the owner to inspect.
                self.release_fiber(fiber)?;
                report.refused += 1;
                let _ = e;
                return Ok(report);
            }
        };
        let rows: Vec<EffectRow> = self.store.read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {EFFECT_COLUMNS} FROM effects WHERE fiber_id = ?1 AND state IN {UNDONE}
                 ORDER BY id DESC"
            ))?;
            let rows = stmt.query_map([fiber], effect_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        for row in rows {
            self.dispose_effect(cause, &record, row, &mut report)
                .await?;
        }
        let remaining: i64 = self.store.read(|conn| {
            Ok(conn.query_row(
                &format!("SELECT COUNT(*) FROM effects WHERE fiber_id = ?1 AND state IN {UNDONE}"),
                [fiber],
                |r| r.get(0),
            )?)
        })?;
        if remaining == 0 {
            self.store.write(|tx| {
                tx.conn().execute(
                    "UPDATE fibers SET state = 'disposed', owner = NULL, lease_until = NULL
                     WHERE id = ?1 AND owner = ?2",
                    params![fiber, self.owner],
                )?;
                tx.audit(
                    cause,
                    "journal.fiber.disposed",
                    fiber,
                    &serde_json::json!({}),
                )
            })?;
            report.complete = true;
        } else {
            self.release_fiber(fiber)?;
        }
        Ok(report)
    }

    fn release_fiber(&self, fiber: &str) -> Result<()> {
        self.store.write(|tx| {
            tx.conn().execute(
                "UPDATE fibers SET owner = NULL, lease_until = NULL WHERE id = ?1 AND owner = ?2",
                params![fiber, self.owner],
            )?;
            Ok(())
        })
    }

    fn check_row(
        &self,
        row: &EffectRow,
    ) -> Result<(serde_json::Value, Option<serde_json::Value>), Refusal> {
        self.verify(
            &effect_bytes(
                row.id,
                &row.fiber_id,
                &row.kind,
                row.version,
                row.payload.as_deref(),
                row.handle.as_deref(),
            ),
            row.tag.as_deref(),
        )?;
        let payload: serde_json::Value =
            serde_json::from_str(row.payload.as_deref().unwrap_or("null"))
                .map_err(|e| Refusal(format!("payload is not JSON: {e}")))?;
        check_untrusted(&payload)?;
        let handle = match &row.handle {
            None => None,
            Some(h) => {
                let h: serde_json::Value = serde_json::from_str(h)
                    .map_err(|e| Refusal(format!("handle is not JSON: {e}")))?;
                check_untrusted(&h)?;
                Some(h)
            }
        };
        Ok((payload, handle))
    }

    fn refuse(&self, cause: &Cause, row: &EffectRow, reason: &Refusal) -> Result<()> {
        self.store.write(|tx| {
            tx.conn().execute(
                "UPDATE effects SET state = 'refused', last_error = ?1, owner = NULL,
                                    lease_until = NULL
                 WHERE id = ?2",
                params![reason.0, row.id],
            )?;
            if row.state == "refused" {
                return Ok(()); // Tried again: the first refusal is on record.
            }
            tx.audit(
                cause,
                "journal.refused",
                &row.fiber_id,
                &serde_json::json!({ "effect": row.id, "kind": row.kind, "reason": reason.0 }),
            )
        })
    }

    async fn dispose_effect(
        &self,
        cause: &Cause,
        fiber: &FiberRecord,
        row: EffectRow,
        report: &mut DisposeReport,
    ) -> Result<()> {
        let now = now_ms();
        let leased = row.lease_until.is_some_and(|l| l > now);
        if matches!(row.state.as_str(), "intent" | "disposing")
            && leased
            && row.owner.as_deref() != Some(&self.owner)
        {
            report.pending_intents += 1;
            return Ok(());
        }
        let (payload, handle) = match self.check_row(&row) {
            Ok(values) => values,
            Err(reason) => {
                self.refuse(cause, &row, &reason)?;
                report.refused += 1;
                return Ok(());
            }
        };
        let Some(compensator) = self.compensators().get(&row.kind).cloned() else {
            report.missing.push(row.kind.clone());
            return Ok(());
        };
        let prepared = match compensator.prepare(
            row.id,
            fiber.clone(),
            self.roots.clone(),
            row.version,
            payload,
            handle,
        ) {
            Ok(p) => p,
            Err(reason) => {
                self.refuse(cause, &row, &reason)?;
                report.refused += 1;
                return Ok(());
            }
        };
        let claimed = self.store.write(|tx| {
            let n = tx.conn().execute(
                "UPDATE effects SET state = 'disposing', owner = ?1, lease_until = ?2,
                                    attempts = attempts + 1
                 WHERE id = ?3 AND state = ?4 AND (owner IS ?5 OR lease_until IS NULL
                                                   OR lease_until <= ?6)",
                params![
                    self.owner,
                    now + ms(self.options.claim_lease),
                    row.id,
                    row.state,
                    row.owner,
                    now
                ],
            )?;
            Ok(n == 1)
        })?;
        if !claimed {
            report.pending_intents += 1;
            return Ok(());
        }
        let outcome = AssertUnwindSafe(prepared.future).catch_unwind().await;
        let error = match outcome {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(e.to_string()),
            Err(_) => Some("compensator panicked".to_owned()),
        };
        self.finish_effect(cause, &row, error.as_deref())?;
        if error.is_some() {
            report.failed += 1;
        } else {
            report.disposed += 1;
        }
        Ok(())
    }

    fn finish_effect(&self, cause: &Cause, row: &EffectRow, error: Option<&str>) -> Result<()> {
        self.store.write(|tx| {
            match error {
                None => {
                    tx.conn().execute(
                        "UPDATE effects SET state = 'disposed', payload = NULL, handle = NULL,
                                            owner = NULL, lease_until = NULL, last_error = NULL,
                                            tag = NULL
                         WHERE id = ?1 AND owner = ?2",
                        params![row.id, self.owner],
                    )?;
                    tx.audit(
                        cause,
                        "journal.disposed",
                        &row.fiber_id,
                        &serde_json::json!({ "effect": row.id, "kind": row.kind }),
                    )?;
                }
                Some(message) => {
                    tx.conn().execute(
                        "UPDATE effects SET state = 'failed', last_error = ?1, owner = NULL,
                                            lease_until = NULL
                         WHERE id = ?2 AND owner = ?3",
                        params![message, row.id, self.owner],
                    )?;
                    tx.audit(
                        cause,
                        "journal.failed",
                        &row.fiber_id,
                        &serde_json::json!({ "effect": row.id, "kind": row.kind }),
                    )?;
                }
            }
            Ok(())
        })
    }

    /// Garbage collection: disposes expired fibers, resumes interrupted disposals and compensates
    /// intents (and effect disposals) whose writer did not finish within its lease.
    ///
    /// # Errors
    ///
    /// A database error.
    pub async fn gc(&self, cause: &Cause) -> Result<GcReport> {
        let now = now_ms();
        let mut report = GcReport::default();
        let ids = |sql: &str| -> Result<Vec<String>> {
            self.store.read(|conn| {
                let mut stmt = conn.prepare(sql)?;
                let rows = stmt.query_map([now], |r| r.get(0))?;
                Ok(rows.collect::<Result<Vec<String>, _>>()?)
            })
        };
        for id in ids(
            "SELECT id FROM fibers WHERE state = 'active' AND expires_at IS NOT NULL
               AND expires_at <= ?1 ORDER BY created_at",
        )? {
            let r = self.dispose_fiber(cause, &id).await?;
            if !r.busy {
                report.expired += 1;
            }
            report.fibers.push(r);
        }
        for id in ids("SELECT id FROM fibers WHERE state = 'disposing'
               AND (lease_until IS NULL OR lease_until <= ?1) ORDER BY created_at")?
        {
            let r = self.dispose_fiber(cause, &id).await?;
            if !r.busy {
                report.resumed += 1;
            }
            report.fibers.push(r);
        }
        let stale: Vec<EffectRow> = self.store.read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {} FROM effects e JOIN fibers f ON f.id = e.fiber_id
                 WHERE f.state = 'active' AND e.state IN ('intent', 'disposing')
                   AND (e.lease_until IS NULL OR e.lease_until <= ?1)
                 ORDER BY e.id DESC",
                EFFECT_COLUMNS
                    .split(", ")
                    .map(|c| format!("e.{c}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))?;
            let rows = stmt.query_map([now], effect_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        for row in stale {
            let Ok(fiber) = self.load_fiber(&row.fiber_id) else {
                continue;
            };
            let mut r = DisposeReport {
                fiber: row.fiber_id.clone(),
                ..DisposeReport::default()
            };
            self.dispose_effect(cause, &fiber, row, &mut r).await?;
            report.recovered += r.disposed;
            report.fibers.push(r);
        }
        Ok(report)
    }

    /// Journal and audit health, without payloads or handles.
    ///
    /// # Errors
    ///
    /// A database error.
    pub fn report(&self) -> Result<JournalReport> {
        let mut report = JournalReport::default();
        let rows: Vec<(EffectRow, Option<String>)> = self.store.read(|conn| {
            for (table, map) in [
                ("fibers", &mut report.fibers),
                ("effects", &mut report.effects),
            ] {
                let mut stmt = conn.prepare(&format!(
                    "SELECT state, COUNT(*) FROM {table} GROUP BY state"
                ))?;
                let counts =
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
                for c in counts {
                    let (state, n) = c?;
                    map.insert(state, usize::try_from(n).unwrap_or(0));
                }
            }
            let mut stmt = conn.prepare(&format!(
                "SELECT {EFFECT_COLUMNS}, last_error FROM effects
                 WHERE state IN ('intent', 'open', 'disposing', 'failed', 'refused') ORDER BY id"
            ))?;
            let rows = stmt.query_map([], |r| Ok((effect_row(r)?, r.get(10)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        for (row, last_error) in rows {
            let reference = |detail: Option<String>| EffectRef {
                id: row.id,
                fiber: row.fiber_id.clone(),
                kind: row.kind.clone(),
                state: row.state.clone(),
                detail,
            };
            if row.state == "refused" {
                report.refused.push(reference(last_error));
                continue;
            }
            if let Err(reason) = self.check_row(&row) {
                report.refused.push(reference(Some(reason.0)));
                continue;
            }
            if !self.has_compensator(&row.kind) {
                report.missing_compensators.push(reference(None));
            }
            if row.state == "failed" {
                report.failed.push(reference(last_error));
            }
        }
        let live_fibers: Vec<(String, String, String)> = self.store.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, kind, state FROM fibers WHERE state IN ('active', 'disposing') ORDER BY created_at",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        for (id, kind, state) in live_fibers {
            if let Err(e) = self.load_fiber(&id) {
                report.refused.push(EffectRef {
                    id: 0,
                    fiber: id,
                    kind,
                    state,
                    detail: Some(e.to_string()),
                });
            }
        }
        match audit::verify(&self.store)? {
            Ok(n) => report.audit_records = Some(n),
            Err(chain_break) => report.audit_break = Some(chain_break.to_string()),
        }
        Ok(report)
    }
}

use std::future::Future;
