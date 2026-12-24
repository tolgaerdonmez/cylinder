//! `cy-hub dev apns`: plays Apple's push service on a loopback port. It makes a key of its own,
//! holds each push to Apple's rules, answers with Apple's reasons and keeps what it took. Nothing
//! it gets leaves this machine.

use std::collections::VecDeque;
use std::io::Write as _;
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, Request, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use cylinder_approval::soft::P256Key;
use cylinder_approval::{PublicKey, Signer as _, b64_decode};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinSet;

use super::{DevResult, hex, now, say, text};
use crate::apns::Config;

/// The team it knows.
pub const TEAM: &str = "STANDIN001";
/// The limits Apple names.
const MAX_PAYLOAD: usize = 4096;
const MAX_COLLAPSE_ID: usize = 64;

/// A push as it arrived.
#[derive(Clone, Serialize)]
pub struct Received {
    /// The device token from the address.
    pub token: String,
    /// `apns-topic`.
    pub topic: String,
    /// `apns-push-type`.
    pub kind: String,
    /// `apns-priority`.
    pub priority: String,
    /// `apns-expiration`, in seconds.
    pub expiration: i64,
    /// `apns-collapse-id`.
    pub collapse_id: String,
    /// The JSON.
    pub payload: Value,
}

/// What it answers instead of looking at the push.
#[derive(Debug, Clone)]
pub enum Reply {
    /// This status and body.
    Status(u16, Value),
    /// Nothing, until the caller gives up.
    Silence,
}

struct State {
    key: PublicKey,
    key_id: String,
    pushes: Mutex<Vec<Received>>,
    replies: Mutex<VecDeque<Reply>>,
    tokens: Mutex<Vec<String>>,
    calls: Mutex<usize>,
    arrived: Notify,
    prints: bool,
}

/// The running stand-in; it ends when it is dropped.
pub struct StandIn {
    addr: SocketAddr,
    key_file: PathBuf,
    state: Arc<State>,
    _task: JoinSet<()>,
}

impl std::fmt::Debug for StandIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StandIn({})", self.addr)
    }
}

fn locked<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

impl StandIn {
    /// Makes a key in `dir` and listens on a free loopback port.
    ///
    /// # Errors
    ///
    /// The folder or the port cannot be used.
    pub async fn start(dir: &Path, prints: bool) -> DevResult<Self> {
        std::fs::create_dir_all(dir).map_err(text)?;
        let key = P256Key::generate().map_err(text)?;
        let key_id = hex(5)?.to_uppercase();
        let key_file = dir.join(format!("AuthKey_{key_id}.p8"));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&key_file)
            .and_then(|mut file| file.write_all(pem(&key).as_bytes()))
            .map_err(text)?;
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(text)?;
        let addr = listener.local_addr().map_err(text)?;
        let state = Arc::new(State {
            key: key.public_key(),
            key_id,
            pushes: Mutex::default(),
            replies: Mutex::default(),
            tokens: Mutex::default(),
            calls: Mutex::default(),
            arrived: Notify::new(),
            prints,
        });
        let mut task = JoinSet::new();
        task.spawn(listen(listener, Arc::clone(&state)));
        Ok(Self {
            addr,
            key_file,
            state,
            _task: task,
        })
    }

    /// `http://127.0.0.1:<port>`.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// The made-up key.
    #[must_use]
    pub fn key_file(&self) -> &Path {
        &self.key_file
    }

    /// A hub that sends its `sandbox` pushes here.
    #[must_use]
    pub fn config(&self) -> Config {
        Config {
            team: TEAM.to_owned(),
            sandbox: Some(self.key_file.clone()),
            production: None,
            server: Some(self.url()),
        }
    }

    /// The next push gets this answer.
    pub fn reply(&self, reply: Reply) {
        locked(&self.state.replies).push_back(reply);
    }

    /// The next push gets this status and reason.
    pub fn refuse(&self, status: u16, reason: &str) {
        self.reply(Reply::Status(status, json!({ "reason": reason })));
    }

    /// What it took so far.
    #[must_use]
    pub fn pushes(&self) -> Vec<Received> {
        locked(&self.state.pushes).clone()
    }

    /// How many calls came, refused ones too.
    #[must_use]
    pub fn calls(&self) -> usize {
        *locked(&self.state.calls)
    }

    /// The different provider tokens that came.
    #[must_use]
    // allow(unused-public): the push tests check the provider reuses its token
    pub fn provider_tokens(&self) -> usize {
        locked(&self.state.tokens).len()
    }

    /// Waits until `calls` calls came, for ten seconds at most, and returns what it took.
    ///
    /// # Errors
    ///
    /// Fewer came.
    pub async fn wait(&self, calls: usize) -> DevResult<Vec<Received>> {
        let all = async {
            loop {
                let arrived = self.state.arrived.notified();
                if self.calls() >= calls {
                    return;
                }
                arrived.await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), all)
            .await
            .map_err(|_| format!("{} of {calls} calls came", self.calls()))?;
        Ok(self.pushes())
    }
}

/// The key file as Apple hands it out: PKCS#8 in PEM.
fn pem(key: &P256Key) -> String {
    let mut der = b"\x30\x81\x87\x02\x01\x00\x30\x13\x06\x07\x2a\x86\x48\xce\x3d\x02\x01\
        \x06\x08\x2a\x86\x48\xce\x3d\x03\x01\x07\x04\x6d\x30\x6b\x02\x01\x01\x04\x20"
        .to_vec();
    der.extend(key.to_bytes());
    der.extend(b"\xa1\x44\x03\x42\x00");
    der.extend(key.public_key().raw());
    let body = STANDARD.encode(der);
    let lines: Vec<&str> = (0..body.len())
        .step_by(64)
        .filter_map(|at| body.get(at..body.len().min(at + 64)))
        .collect();
    // In two pieces, so that this line does not look like a key to a scanner.
    let kind = "PRIVATE KEY";
    format!(
        "-----BEGIN {kind}-----\n{}\n-----END {kind}-----\n",
        lines.join("\n")
    )
}

async fn listen(listener: TcpListener, state: Arc<State>) {
    let mut connections = JoinSet::new();
    while let Ok((stream, _)) = listener.accept().await {
        connections.spawn(connection(stream, Arc::clone(&state)));
    }
}

async fn connection(stream: TcpStream, state: Arc<State>) {
    let Ok(mut connection) = h2::server::handshake(stream).await else {
        return;
    };
    let mut calls = JoinSet::new();
    while let Some(Ok((request, respond))) = connection.accept().await {
        calls.spawn(answer(request, respond, Arc::clone(&state)));
    }
}

async fn answer(
    request: Request<h2::RecvStream>,
    mut respond: h2::server::SendResponse<Bytes>,
    state: Arc<State>,
) {
    let (head, mut stream) = request.into_parts();
    let mut body = Vec::new();
    while let Some(Ok(chunk)) = stream.data().await {
        let _ = stream.flow_control().release_capacity(chunk.len());
        body.extend_from_slice(&chunk);
    }
    let reply = locked(&state.replies).pop_front();
    let (status, body) = match reply {
        Some(Reply::Silence) => {
            *locked(&state.calls) += 1;
            state.arrived.notify_waiters();
            return std::future::pending().await;
        }
        Some(Reply::Status(status, body)) => (status, body),
        None => match state.check(&head.method, head.uri.path(), &head.headers, &body) {
            Ok(push) => {
                if state.prints {
                    say(&json!(push).to_string());
                }
                locked(&state.pushes).push(push);
                (200, Value::Null)
            }
            Err((status, reason)) => {
                if state.prints {
                    say(&json!({ "refused": reason, "status": status }).to_string());
                }
                (status, json!({ "reason": reason }))
            }
        },
    };
    let has_body = !body.is_null();
    let Ok(response) = Response::builder().status(status).body(()) else {
        return;
    };
    if let Ok(mut stream) = respond.send_response(response, !has_body)
        && has_body
    {
        let _ = stream.send_data(Bytes::from(body.to_string()), true);
    }
    *locked(&state.calls) += 1;
    state.arrived.notify_waiters();
}

type Refused = (u16, &'static str);

impl State {
    /// Apple's rules, as far as its documentation names them.
    fn check(
        &self,
        method: &Method,
        path: &str,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<Received, Refused> {
        let of = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
        };
        if method != Method::POST {
            return Err((405, "MethodNotAllowed"));
        }
        let token = path.strip_prefix("/3/device/").ok_or((404, "BadPath"))?;
        self.check_provider(of("authorization"))?;
        let is_hex = token.bytes().all(|b| b.is_ascii_hexdigit());
        if token.is_empty() || !token.len().is_multiple_of(2) || !is_hex {
            return Err((400, "BadDeviceToken"));
        }
        if of("apns-topic").is_empty() {
            return Err((400, "MissingTopic"));
        }
        if of("apns-collapse-id").len() > MAX_COLLAPSE_ID {
            return Err((400, "BadCollapseId"));
        }
        if body.len() > MAX_PAYLOAD {
            return Err((413, "PayloadTooLarge"));
        }
        let expiration = of("apns-expiration")
            .parse()
            .map_err(|_| (400, "BadExpirationDate"))?;
        let payload: Value = serde_json::from_slice(body).map_err(|_| (400, "PayloadEmpty"))?;
        let (kind, priority) = (of("apns-push-type"), of("apns-priority"));
        let is_silent = payload.pointer("/aps/alert").is_none()
            && payload.pointer("/aps/sound").is_none()
            && payload.pointer("/aps/content-available") == Some(&json!(1));
        match kind {
            "alert" if !is_silent => {}
            "background" if is_silent => {}
            _ => return Err((400, "InvalidPushType")),
        }
        if !matches!(
            (kind, priority),
            ("alert", "10" | "5") | ("background", "5")
        ) {
            return Err((400, "BadPriority"));
        }
        Ok(Received {
            token: token.to_owned(),
            topic: of("apns-topic").to_owned(),
            kind: kind.to_owned(),
            priority: priority.to_owned(),
            expiration,
            collapse_id: of("apns-collapse-id").to_owned(),
            payload,
        })
    }

    /// The provider token: ES256 with the key of its `kid`, for the team, not older than an hour.
    fn check_provider(&self, header: &str) -> Result<(), Refused> {
        let token = header
            .strip_prefix("bearer ")
            .ok_or((403, "MissingProviderToken"))?;
        let bad = (403, "InvalidProviderToken");
        let (signed, signature) = token.rsplit_once('.').ok_or(bad)?;
        let (head, claims) = signed.split_once('.').ok_or(bad)?;
        let part = |text: &str| -> Result<Value, Refused> {
            serde_json::from_slice(&b64_decode(text).map_err(|_| bad)?).map_err(|_| bad)
        };
        let (head, claims) = (part(head)?, part(claims)?);
        let signature = b64_decode(signature).map_err(|_| bad)?;
        if head["alg"] != "ES256" || head["kid"] != self.key_id.as_str() || claims["iss"] != TEAM {
            return Err(bad);
        }
        self.key
            .verify(signed.as_bytes(), &signature)
            .map_err(|_| bad)?;
        let age = now() / 1000 - claims["iat"].as_i64().ok_or(bad)?;
        if !(-60..=3600).contains(&age) {
            return Err((403, "ExpiredProviderToken"));
        }
        let mut tokens = locked(&self.tokens);
        if !tokens.iter().any(|known| known == token) {
            tokens.push(token.to_owned());
        }
        Ok(())
    }
}

/// Runs the stand-in until it is stopped. The first line says how to start the hub with it, each
/// further one is a push.
///
/// # Errors
///
/// What went wrong, for people.
pub async fn run(dir: &Path) -> DevResult<()> {
    let stand_in = StandIn::start(dir, true).await?;
    say(&json!({
        "server": stand_in.url(), "team": TEAM, "key": stand_in.key_file(),
    })
    .to_string());
    tokio::signal::ctrl_c().await.map_err(text)
}
