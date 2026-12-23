//! Starts the hub: folder, listeners, routes and the clockwork behind them.

use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use axum::Router;
use axum::routing::{delete, get, post, put};
use cylinder_approval::{PublicKey, Roster, Verified};
use rusqlite::Connection;
use tokio::net::{TcpListener, UnixListener, UnixStream};
use tokio::sync::{Notify, watch};
use tokio::task::JoinSet;

use crate::apns::{self, Apns};
use crate::error::{ApiError, ApiResult};
use crate::store::{self, DAY_MS, Store, Tx, retain, sweep};
use crate::{api_box, api_client, events, feed, grants, local, push};

/// The longest a summary call may wait.
pub const MAX_WAIT_S: i64 = 300;
/// The largest body of a client call, and of one request.
pub const MAX_BODY: usize = 65_536;
/// The largest list page.
pub const MAX_PAGE: i64 = 200;
/// The port the contract names for loopback.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:7717";

const HOUR: Duration = Duration::from_hours(1);

/// The hub as its handlers share it.
pub type Shared = Arc<Hub>;

/// Where the hub gets the time (unix milliseconds); tests set their own.
#[derive(Clone)]
pub struct Clock(Arc<dyn Fn() -> i64 + Send + Sync>);

impl Clock {
    /// A clock that asks `f`.
    pub fn new(f: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new(|| jiff::Timestamp::now().as_millisecond())
    }
}

impl fmt::Debug for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Clock")
    }
}

/// The box the hub runs next to.
#[derive(Debug, Clone)]
pub struct Local {
    /// Its name on the roster.
    pub name: String,
    /// The `cy` that syncs it.
    pub program: PathBuf,
}

/// How to run the hub.
#[derive(Debug, Clone)]
pub struct Options {
    /// The hub's own folder.
    pub dir: PathBuf,
    /// The loopback address; port 0 picks a free one. `None` serves the socket only.
    pub listen: Option<SocketAddr>,
    /// The Unix socket.
    pub socket: Option<PathBuf>,
    /// The owner key to pin; else the first roster's.
    pub owner_key: Option<PublicKey>,
    /// The box to start the sync of.
    pub local: Option<Local>,
    /// The command to run for each new pending request.
    pub on_pending: Option<String>,
    /// Apple's keys, to tell devices about requests while their app is closed.
    pub push: Option<apns::Config>,
    /// How long a decision or command waits for its box before the answer says so.
    pub confirm_wait: Duration,
    /// The time.
    pub clock: Clock,
}

impl Options {
    /// The defaults for a hub in `dir` on a free loopback port.
    #[must_use]
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            listen: Some(SocketAddr::from(([127, 0, 0, 1], 0))),
            socket: None,
            owner_key: None,
            local: None,
            on_pending: None,
            push: None,
            confirm_wait: Duration::from_secs(3),
            clock: Clock::default(),
        }
    }
}

/// The running hub's state.
#[derive(Debug)]
pub struct Hub {
    /// The database.
    pub(crate) store: Store,
    /// How it was started.
    pub options: Options,
    /// This hub's random name.
    pub id: String,
    /// The way to Apple, when there is a usable key.
    pub(crate) apns: Option<Apns>,
    roster: RwLock<Option<Arc<Verified<Roster>>>>,
    changes: watch::Sender<i64>,
    local_wake: Arc<Notify>,
}

impl Hub {
    /// The time now.
    #[must_use]
    pub fn now(&self) -> i64 {
        (self.options.clock.0)()
    }

    /// The roster held now.
    ///
    /// # Errors
    ///
    /// `unauthenticated` while the hub has none: nobody can call yet.
    pub fn roster(&self) -> ApiResult<Arc<Verified<Roster>>> {
        self.maybe_roster()
            .ok_or_else(|| ApiError::unauthenticated("this hub has no roster yet"))
    }

    /// The newest number given to a change.
    ///
    /// # Errors
    ///
    /// A database error.
    pub fn store_seq(&self) -> ApiResult<i64> {
        self.store.read(store::seq)
    }

    /// The roster held now, if any.
    #[must_use]
    pub fn maybe_roster(&self) -> Option<Arc<Verified<Roster>>> {
        self.roster
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Runs `f` with the held roster while no other call can replace it; `f` returns the new one.
    ///
    /// # Errors
    ///
    /// The error of `f`.
    pub fn replace_roster(
        &self,
        f: impl FnOnce(Option<&Verified<Roster>>) -> ApiResult<Option<Verified<Roster>>>,
    ) -> ApiResult<()> {
        let mut held = self.roster.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(new) = f(held.as_deref())? {
            *held = Some(Arc::new(new));
        }
        Ok(())
    }

    /// Runs a write transaction and wakes waiting calls when it changed something.
    ///
    /// # Errors
    ///
    /// The error of `f`; nothing is written then.
    pub fn write<T>(&self, f: impl FnOnce(&Tx<'_>) -> ApiResult<T>) -> ApiResult<T> {
        let (out, changed) = self.store.write(self.now(), f)?;
        if let Some(seq) = changed {
            self.changes.send_replace(seq);
        }
        Ok(out)
    }

    /// A receiver that sees every change after this call.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<i64> {
        self.changes.subscribe()
    }

    /// Waits up to `seconds` until `check` gives a value, looking again after every change.
    ///
    /// # Errors
    ///
    /// The error of `check`.
    pub async fn wait<T>(
        &self,
        seconds: i64,
        check: impl FnMut() -> ApiResult<Option<T>>,
    ) -> ApiResult<Option<T>> {
        let seconds = u64::try_from(seconds).unwrap_or(0);
        self.wait_for(Duration::from_secs(seconds), check).await
    }

    /// [`Hub::wait`] with a duration.
    ///
    /// # Errors
    ///
    /// The error of `check`.
    pub async fn wait_for<T>(
        &self,
        time: Duration,
        mut check: impl FnMut() -> ApiResult<Option<T>>,
    ) -> ApiResult<Option<T>> {
        let mut changes = self.subscribe();
        let end = tokio::time::Instant::now() + time;
        loop {
            if let Some(found) = check()? {
                return Ok(Some(found));
            }
            match tokio::time::timeout_at(end, changes.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => return check(),
            }
        }
    }

    /// Starts the local box's sync when `name` is the local box.
    pub fn wake_box(&self, name: &str) {
        if self.options.local.as_ref().is_some_and(|l| l.name == name) {
            self.local_wake.notify_one();
        }
    }
}

/// A hub that serves until it is dropped.
#[derive(Debug)]
pub struct Running {
    /// The loopback address.
    pub addr: Option<SocketAddr>,
    /// The hub's state.
    pub hub: Shared,
    socket: Option<PathBuf>,
    tasks: JoinSet<()>,
}

impl Running {
    /// `http://127.0.0.1:<port>`, or `unix:<path>` without a loopback address.
    #[must_use]
    pub fn url(&self) -> String {
        match (&self.addr, &self.socket) {
            (Some(addr), _) => format!("http://{addr}"),
            (None, Some(path)) => format!("unix:{}", path.display()),
            (None, None) => String::new(),
        }
    }

    /// Waits until a listener stops, which it does not do by itself.
    pub async fn stopped(&mut self) {
        self.tasks.join_next().await;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(path) = &self.socket {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Opens the hub's folder and serves.
///
/// # Errors
///
/// A folder that is cylinder's own, an address that is not loopback, a pinned owner key that
/// differs from `owner_key`, or a listener or database that cannot be opened.
pub async fn start(options: Options) -> Result<Running, String> {
    let dir = &options.dir;
    if dir.join("cylinder.db").exists() {
        return Err(format!(
            "{} holds cylinder's state; the hub needs a folder of its own",
            dir.display()
        ));
    }
    if options.listen.is_none() && options.socket.is_none() {
        return Err("nothing to listen on: give an address or a socket".to_owned());
    }
    private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let store =
        Store::open(dir, (options.clock.0)()).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (id, roster) = load(&store, options.owner_key.as_ref()).map_err(|e| e.message)?;
    let apns = options.push.as_ref().and_then(Apns::open);
    let hub = Arc::new(Hub {
        store,
        id,
        apns,
        roster: RwLock::new(roster.map(Arc::new)),
        changes: watch::Sender::new(0),
        local_wake: Arc::new(Notify::new()),
        options,
    });
    let app = routes(Arc::clone(&hub));
    let mut tasks = JoinSet::new();
    let mut addr = None;
    if let Some(listen) = hub.options.listen {
        if !listen.ip().is_loopback() {
            return Err(format!(
                "{listen} is not a loopback address; put Tailscale Serve in front for other machines"
            ));
        }
        let listener = TcpListener::bind(listen)
            .await
            .map_err(|e| format!("{listen}: {e}"))?;
        addr = listener.local_addr().ok();
        let app = app.clone();
        tasks.spawn(async move { report(axum::serve(listener, app).await) });
    }
    if let Some(path) = &hub.options.socket {
        let listener = bind_socket(path)
            .await
            .map_err(|e| format!("{}: {e}", path.display()))?;
        tasks.spawn(async move { report(axum::serve(listener, app).await) });
    }
    tasks.spawn(clockwork(Arc::clone(&hub)));
    if hub.apns.is_some() {
        tasks.spawn(push::run(Arc::clone(&hub)));
    }
    if let Some(l) = &hub.options.local {
        tasks.spawn(local::run(l.program.clone(), Arc::clone(&hub.local_wake)));
    }
    Ok(Running {
        addr,
        socket: hub.options.socket.clone(),
        hub,
        tasks,
    })
}

fn report(result: std::io::Result<()>) {
    if let Err(e) = result {
        eprintln!("cy-hub: a listener stopped: {e}");
    }
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// Binds a socket only its own user can open. A socket nobody answers on is left over from an
/// earlier run and replaced.
async fn bind_socket(path: &Path) -> std::io::Result<UnixListener> {
    use std::io::{Error, ErrorKind};
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if !meta.file_type().is_socket() {
            return Err(Error::new(ErrorKind::AlreadyExists, "not a socket"));
        }
        if UnixStream::connect(path).await.is_ok() {
            return Err(Error::new(ErrorKind::AddrInUse, "another hub serves it"));
        }
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// The hub's name and the stored roster, checked again under the pinned key.
fn load(store: &Store, owner: Option<&PublicKey>) -> ApiResult<(String, Option<Verified<Roster>>)> {
    let ((id, roster), _) = store.write(0, |tx| {
        let id = if let Some(id) = store::meta(tx.conn, "hub_id")? {
            id
        } else {
            let id = format!("hub_{}", crate::random_hex(4)?);
            store::set_meta(tx.conn, "hub_id", &id)?;
            id
        };
        let pinned = store::meta(tx.conn, "owner_key")?;
        match (&pinned, owner) {
            (Some(pinned), Some(given)) if *pinned != given.to_string() => {
                return Err(ApiError::invalid(
                    "this hub's folder is pinned to another owner key; use an empty folder",
                ));
            }
            (None, Some(given)) => store::set_meta(tx.conn, "owner_key", &given.to_string())?,
            _ => {}
        }
        Ok((id, api_box::stored_roster(tx.conn)?))
    })?;
    Ok((id, roster))
}

/// The pinned owner key.
///
/// # Errors
///
/// A database error.
pub fn owner_key(conn: &Connection) -> ApiResult<Option<PublicKey>> {
    Ok(store::meta(conn, "owner_key")?.and_then(|k| PublicKey::parse(&k).ok()))
}

/// Moves overdue things when their time comes, and drops old ones every hour.
async fn clockwork(hub: Shared) {
    let mut changes = hub.subscribe();
    let mut next_drop = tokio::time::Instant::now();
    loop {
        if tokio::time::Instant::now() >= next_drop {
            next_drop += HOUR;
            if let Err(e) = hub.write(retain) {
                eprintln!("cy-hub: {e}");
            }
        }
        changes.borrow_and_update();
        let due = hub.write(sweep).ok().flatten();
        let ms = due.map_or(DAY_MS, |at| at - hub.now()).clamp(50, 60_000);
        let sleep = Duration::from_millis(u64::try_from(ms).unwrap_or(1000));
        let _ = tokio::time::timeout(sleep, changes.changed()).await;
    }
}

/// Every route of `cylinder-hub/1`.
fn routes(hub: Shared) -> Router {
    Router::new()
        .route("/v1/info", get(api_client::info))
        .route("/v1/pair/{id}/claim", post(api_client::claim))
        .route("/v1/pair/{id}", get(api_client::pairing))
        .route("/v1/summary", get(events::summary))
        .route("/v1/requests", get(api_client::requests))
        .route("/v1/requests/{id}", get(api_client::request))
        .route("/v1/requests/{id}/decision", post(api_client::decide))
        .route("/v1/activity", get(feed::activity))
        .route("/v1/activity/stats", get(feed::stats))
        .route("/v1/grants", get(grants::list))
        .route("/v1/grants/{box}/{grant}", get(grants::detail))
        .route("/v1/commands", post(api_client::command))
        .route("/v1/commands/{id}", get(api_client::command_state))
        .route("/v1/events", get(events::stream))
        .route("/v1/roster", get(api_client::roster))
        .route("/v1/devices", get(api_client::devices))
        .route("/v1/devices/self", delete(api_client::leave))
        .route(
            "/v1/devices/self/push",
            put(push::register).delete(push::unregister),
        )
        .route("/v1/box/sync", post(api_box::sync))
        .route("/v1/box/roster", put(api_box::put_roster))
        .route("/v1/box/pairings/{id}", post(api_box::pairing))
        .fallback(|| async { ApiError::not_found("no such call") })
        .method_not_allowed_fallback(|| async {
            ApiError::new(405, "invalid", "this path has no such method")
        })
        .with_state(hub)
}
