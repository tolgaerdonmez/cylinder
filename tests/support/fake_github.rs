//! A fake GitHub for tests: REST endpoints the github-app plugin uses, the OAuth device and
//! refresh flows, and git smart HTTP through `git http-backend`, all on one local port.
//!
//! It checks App JWTs against the App's public key and its own clock (which can run behind the
//! real one), hands out tokens, accepts git requests only with a live token that covers the
//! repository, and records every request.

#![allow(
    dead_code,
    clippy::cast_possible_truncation,
    reason = "test support: used in parts, with small numbers"
)]

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};

/// A recorded request.
#[derive(Debug, Clone)]
pub struct Req {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Req {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub fn form(&self) -> HashMap<String, String> {
        String::from_utf8_lossy(&self.body)
            .split('&')
            .filter_map(|p| p.split_once('='))
            .map(|(k, v)| (k.to_owned(), urldecode(v)))
            .collect()
    }
}

fn urldecode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("00");
                out.push(u8::from_str_radix(hex, 16).unwrap_or(b'?'));
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// An installation of the fake App.
#[derive(Debug, Clone)]
pub struct Inst {
    pub id: u64,
    pub login: String,
    pub account_id: u64,
    pub repos: Vec<String>,
}

impl Inst {
    fn json(&self, permissions: &Value) -> Value {
        json!({ "id": self.id, "account": { "login": self.login, "id": self.account_id },
                "permissions": permissions })
    }
}

/// Another GitHub App the fake knows (one per box), with its keys.
#[derive(Debug, Clone)]
pub struct FakeApp {
    pub id: u64,
    pub slug: String,
    pub client_id: String,
    /// Public keys GitHub accepts for the App (several during a rotation).
    pub public_pems: Vec<String>,
    /// Deleted on GitHub: nothing it signs is accepted.
    pub deleted: bool,
}

/// A token the fake issued.
#[derive(Debug, Clone)]
pub struct Tok {
    pub kind: &'static str,
    pub installation: Option<u64>,
    pub repos: Option<Vec<String>>,
    pub permissions: Value,
    pub expires_at: i64,
}

/// A pull request.
#[derive(Debug, Clone, Default)]
pub struct Pr {
    pub body: String,
    pub labels: Vec<String>,
}

/// The fake's state.
pub struct State {
    pub requests: Vec<Req>,
    pub client_id: String,
    pub client_secret: String,
    pub public_pem: String,
    /// The id `GET /app` answers for the main App.
    pub main_app_id: u64,
    /// Every other App (per-box Apps).
    pub apps: Vec<FakeApp>,
    pub installations: Vec<Inst>,
    /// What the App may do in every installation; a mint for more is refused.
    pub app_permissions: Value,
    pub tokens: HashMap<String, Tok>,
    pub revoked: Vec<String>,
    pub mints: usize,
    pub refreshes: usize,
    pub refresh_tokens: HashSet<String>,
    pub user_login: String,
    pub user_id: u64,
    /// Seconds the fake's clock runs ahead (negative: behind) of the real one.
    pub offset_secs: i64,
    pub device_pending: usize,
    pub prs: HashMap<(String, u64), Pr>,
    pub git_root: PathBuf,
    pub conversions: HashMap<String, Value>,
    pub token_ttl_secs: i64,
    pub user_ttl_secs: i64,
    pub git_auth: Vec<(String, String)>,
    /// Make `DELETE /installation/token` fail with a message that echoes the token.
    pub revoke_echo_error: bool,
    counter: u64,
}

impl State {
    pub fn now(&self) -> i64 {
        jiff::Timestamp::now().as_second() + self.offset_secs
    }

    fn next(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    /// Issues a user token pair and returns `(access, refresh)`.
    pub fn issue_user(&mut self) -> (String, String) {
        let n = self.next();
        let access = format!("ghu_fakeUSER{n:04}abcdefghij");
        let refresh = format!("ghr_fakeREFRESH{n:04}abcdefghij");
        let expires_at = self.now() + self.user_ttl_secs;
        self.tokens.insert(
            access.clone(),
            Tok {
                kind: "user",
                installation: None,
                repos: None,
                permissions: Value::Null,
                expires_at,
            },
        );
        self.refresh_tokens.insert(refresh.clone());
        (access, refresh)
    }

    /// Requests matching `method` and a path prefix.
    pub fn count(&self, method: &str, prefix: &str) -> usize {
        self.requests
            .iter()
            .filter(|r| r.method == method && r.path.starts_with(prefix))
            .count()
    }
}

/// A running fake.
pub struct Fake {
    pub url: String,
    pub state: Arc<Mutex<State>>,
}

impl Fake {
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Starts a fake for the App `client_id` with `public_pem`, serving bare repositories from
    /// `git_root`.
    pub fn start(
        client_id: &str,
        client_secret: &str,
        public_pem: &str,
        git_root: PathBuf,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            requests: Vec::new(),
            client_id: client_id.to_owned(),
            client_secret: client_secret.to_owned(),
            public_pem: public_pem.to_owned(),
            main_app_id: 1,
            apps: Vec::new(),
            installations: Vec::new(),
            app_permissions: json!({
                "metadata": "read", "contents": "write", "issues": "write",
                "pull_requests": "write", "workflows": "write", "actions": "write",
                "administration": "write", "checks": "write", "statuses": "write",
                "organization_self_hosted_runners": "write", "members": "read",
            }),
            tokens: HashMap::new(),
            revoked: Vec::new(),
            mints: 0,
            refreshes: 0,
            refresh_tokens: HashSet::new(),
            user_login: "dev".to_owned(),
            user_id: 4242,
            offset_secs: 0,
            device_pending: 1,
            prs: HashMap::new(),
            git_root,
            conversions: HashMap::new(),
            token_ttl_secs: 3600,
            user_ttl_secs: 28_800,
            git_auth: Vec::new(),
            revoke_echo_error: false,
            counter: 0,
        }));
        let shared = state.clone();
        let base = url.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let state = shared.clone();
                let base = base.clone();
                std::thread::spawn(move || {
                    let _ = handle(stream, &state, &base);
                });
            }
        });
        Self { url, state }
    }
}

pub fn read_request(stream: &mut TcpStream) -> std::io::Result<Option<Req>> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        reader.read_line(&mut h)?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    let get = |name: &str| {
        headers
            .iter()
            .find(|(k, _): &&(String, String)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };
    if get("expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue")) {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    let mut body = Vec::new();
    if get("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        loop {
            let mut size = String::new();
            reader.read_line(&mut size)?;
            let n = usize::from_str_radix(size.trim().split(';').next().unwrap_or("0"), 16)
                .unwrap_or(0);
            if n == 0 {
                let mut end = String::new();
                reader.read_line(&mut end)?;
                break;
            }
            let mut chunk = vec![0u8; n];
            reader.read_exact(&mut chunk)?;
            body.extend_from_slice(&chunk);
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf)?;
        }
    } else if let Some(len) = get("content-length").and_then(|v| v.parse::<usize>().ok()) {
        body.resize(len, 0);
        reader.read_exact(&mut body)?;
    }
    Ok(Some(Req {
        method,
        path,
        headers,
        body,
    }))
}

fn http_date(secs: i64) -> String {
    let ts = jiff::Timestamp::from_second(secs).unwrap();
    jiff::fmt::rfc2822::DateTimePrinter::new()
        .timestamp_to_rfc9110_string(&ts)
        .unwrap()
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    headers: &[(&str, String)],
    body: &[u8],
    now: i64,
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nDate: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        reason(status),
        http_date(now),
        body.len()
    );
    for (k, v) in headers {
        let _ = write!(head, "{k}: {v}\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        422 => "Unprocessable Entity",
        _ => "Status",
    }
}

pub fn json_response(
    stream: &mut TcpStream,
    status: u16,
    body: &Value,
    now: i64,
) -> std::io::Result<()> {
    write_response(
        stream,
        status,
        &[
            ("Content-Type", "application/json".to_owned()),
            ("x-ratelimit-remaining", "4999".to_owned()),
        ],
        body.to_string().as_bytes(),
        now,
    )
}

fn error(message: &str, status: u16) -> Value {
    json!({ "message": message, "status": status.to_string() })
}

fn auth_token(req: &Req) -> Option<String> {
    let h = req.header("authorization")?;
    h.strip_prefix("token ")
        .or_else(|| h.strip_prefix("Bearer "))
        .map(str::to_owned)
}

/// Checks an App JWT and returns the id of the App that signed it.
fn check_jwt(state: &State, req: &Req) -> Result<u64, Value> {
    let h = req.header("authorization").unwrap_or_default();
    let Some(jwt) = h.strip_prefix("Bearer ") else {
        return Err(error("A JSON web token could not be decoded", 401));
    };
    let mut v = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::RS256);
    v.validate_exp = false;
    v.required_spec_claims = HashSet::new();
    let mut candidates = vec![(
        state.main_app_id,
        state.client_id.as_str(),
        state.public_pem.as_str(),
    )];
    for app in state.apps.iter().filter(|a| !a.deleted) {
        for pem in &app.public_pems {
            candidates.push((app.id, app.client_id.as_str(), pem.as_str()));
        }
    }
    let mut found = None;
    for (id, client_id, pem) in candidates {
        let key = jsonwebtoken::DecodingKey::from_rsa_pem(pem.as_bytes()).unwrap();
        if let Ok(data) = jsonwebtoken::decode::<Value>(jwt, &key, &v) {
            if data.claims["iss"].as_str() != Some(client_id) {
                continue;
            }
            found = Some((id, data.claims));
            break;
        }
    }
    let Some((id, claims)) = found else {
        return Err(error("A JSON web token could not be decoded", 401));
    };
    let now = state.now();
    let iat = claims["iat"].as_i64().unwrap_or(i64::MAX);
    let exp = claims["exp"].as_i64().unwrap_or(0);
    if iat > now {
        return Err(error(
            "'Issued at' claim ('iat') must be an Integer representing a time in the past.",
            401,
        ));
    }
    if exp > now + 600 || exp <= now {
        return Err(error(
            "'Expiration time' claim ('exp') is too far in the future",
            401,
        ));
    }
    Ok(id)
}

fn live_token(state: &State, token: &str) -> Option<Tok> {
    state
        .tokens
        .get(token)
        .filter(|t| t.expires_at > state.now())
        .cloned()
}

fn iso(secs: i64) -> String {
    jiff::Timestamp::from_second(secs)
        .unwrap()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

#[expect(clippy::too_many_lines, reason = "one router for the whole fake API")]
fn handle(mut stream: TcpStream, shared: &Arc<Mutex<State>>, base: &str) -> std::io::Result<()> {
    let Some(req) = read_request(&mut stream)? else {
        return Ok(());
    };
    shared.lock().unwrap().requests.push(req.clone());
    let (path, query) = req
        .path
        .split_once('?')
        .map_or((req.path.clone(), String::new()), |(p, q)| {
            (p.to_owned(), q.to_owned())
        });
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let is_git = segs.len() >= 3
        && std::path::Path::new(segs[1])
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("git"))
        && matches!(
            segs[2..].join("/").as_str(),
            "info/refs" | "git-upload-pack" | "git-receive-pack"
        );
    if is_git {
        return git(&mut stream, shared, &req, &path, &query);
    }
    let mut st = shared.lock().unwrap();
    let now = st.now();
    let m = req.method.as_str();
    let (status, body): (u16, Value) = match (m, segs.as_slice()) {
        ("GET", ["repos", o, r, "installation"]) => match check_jwt(&st, &req) {
            Err(e) => (401, e),
            Ok(_) => match st.installations.iter().find(|i| {
                i.login.eq_ignore_ascii_case(o) && i.repos.iter().any(|x| x.eq_ignore_ascii_case(r))
            }) {
                Some(i) => (200, i.json(&st.app_permissions)),
                None => (404, error("Not Found", 404)),
            },
        },
        ("GET", ["orgs", o, "installation"]) => match check_jwt(&st, &req) {
            Err(e) => (401, e),
            Ok(_) => match st
                .installations
                .iter()
                .find(|i| i.login.eq_ignore_ascii_case(o))
            {
                Some(i) => (200, i.json(&st.app_permissions)),
                None => (404, error("Not Found", 404)),
            },
        },
        ("GET", ["orgs", o, "actions", "runner-groups"]) => {
            let allowed = auth_token(&req)
                .and_then(|t| live_token(&st, &t))
                .is_some_and(|t| {
                    t.repos.is_none()
                        && t.permissions["organization_self_hosted_runners"] == "write"
                        && st.installations.iter().any(|i| {
                            Some(i.id) == t.installation && i.login.eq_ignore_ascii_case(o)
                        })
                });
            if allowed {
                (
                    200,
                    json!({ "total_count": 1, "runner_groups": [{ "id": 1, "name": "Default" }] }),
                )
            } else {
                (403, error("Resource not accessible by integration", 403))
            }
        }
        ("GET", ["app"]) => match check_jwt(&st, &req) {
            Err(e) => (401, e),
            Ok(id) => {
                let slug = st
                    .apps
                    .iter()
                    .find(|a| a.id == id)
                    .map_or_else(|| "fake-app".to_owned(), |a| a.slug.clone());
                (200, json!({ "id": id, "slug": slug }))
            }
        },
        ("GET", ["app", "installations"]) => match check_jwt(&st, &req) {
            Err(e) => (401, e),
            Ok(_) => (
                200,
                Value::Array(
                    st.installations
                        .iter()
                        .map(|i| i.json(&st.app_permissions))
                        .collect(),
                ),
            ),
        },
        ("POST", ["app", "installations", id, "access_tokens"]) => {
            if let Err(e) = check_jwt(&st, &req) {
                (401, e)
            } else {
                let id: u64 = id.parse().unwrap_or(0);
                let body = req.json();
                let repos: Option<Vec<String>> = body["repositories"].as_array().map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                });
                let covered = st
                    .installations
                    .iter()
                    .find(|i| i.id == id)
                    .is_some_and(|i| {
                        repos
                            .as_ref()
                            .is_none_or(|rs| rs.iter().all(|r| i.repos.contains(r)))
                    });
                let allowed = body["permissions"].as_object().is_none_or(|p| {
                    p.iter().all(|(k, v)| {
                        let have = &st.app_permissions[k];
                        have == v || have == "write" && v == "read"
                    })
                });
                if covered && !allowed {
                    (
                        422,
                        error(
                            "The permissions requested are not granted to this installation.",
                            422,
                        ),
                    )
                } else if covered {
                    st.mints += 1;
                    let n = st.next();
                    let token = format!("ghs_fakeINST{n:04}abcdefghij");
                    let expires_at = now + st.token_ttl_secs;
                    st.tokens.insert(
                        token.clone(),
                        Tok {
                            kind: "installation",
                            installation: Some(id),
                            repos,
                            permissions: body["permissions"].clone(),
                            expires_at,
                        },
                    );
                    (
                        201,
                        json!({ "token": token, "expires_at": iso(expires_at), "permissions": body["permissions"] }),
                    )
                } else {
                    (
                        422,
                        error(
                            "There is at least one repository that does not exist or is not accessible",
                            422,
                        ),
                    )
                }
            }
        }
        ("DELETE", ["installation", "token"]) => {
            let token = auth_token(&req).unwrap_or_default();
            if st.revoke_echo_error {
                (500, error(&format!("upstream failure for {token}"), 500))
            } else if live_token(&st, &token).is_some() {
                st.tokens.remove(&token);
                st.revoked.push(token);
                (204, Value::Null)
            } else {
                (401, error("Bad credentials", 401))
            }
        }
        ("GET", ["user"]) => match auth_token(&req).and_then(|t| live_token(&st, &t)) {
            Some(t) if t.kind == "user" => {
                (200, json!({ "login": st.user_login, "id": st.user_id }))
            }
            _ => (401, error("Bad credentials", 401)),
        },
        ("GET", ["rate_limit"]) => match auth_token(&req).and_then(|t| live_token(&st, &t)) {
            Some(_) => (
                200,
                json!({ "resources": { "core": { "remaining": 4999 } } }),
            ),
            None => (401, error("Bad credentials", 401)),
        },
        ("GET" | "PATCH", ["repos", o, r, "pulls", n]) => {
            if auth_token(&req).and_then(|t| live_token(&st, &t)).is_none() {
                (401, error("Bad credentials", 401))
            } else {
                {
                    let key = (format!("{o}/{r}"), n.parse().unwrap_or(0));
                    if m == "PATCH" {
                        let body = req.json()["body"].as_str().unwrap_or_default().to_owned();
                        st.prs.entry(key.clone()).or_default().body = body;
                    }
                    match st.prs.get(&key) {
                        Some(pr) => (200, json!({ "number": key.1, "body": pr.body })),
                        None => (404, error("Not Found", 404)),
                    }
                }
            }
        }
        ("POST", ["repos", o, r, "issues", n, "labels"]) => {
            if auth_token(&req).and_then(|t| live_token(&st, &t)).is_none() {
                (401, error("Bad credentials", 401))
            } else {
                {
                    let key = (format!("{o}/{r}"), n.parse().unwrap_or(0));
                    let labels: Vec<String> = req.json()["labels"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default();
                    let pr = st.prs.entry(key).or_default();
                    pr.labels.extend(labels);
                    (200, json!([]))
                }
            }
        }
        ("POST", ["app-manifests", code, "conversions"]) => match st.conversions.get(*code) {
            Some(v) => (201, v.clone()),
            None => (404, error("Not Found", 404)),
        },
        ("POST", ["login", "device", "code"]) => (
            200,
            json!({
                "device_code": "fake-device-code-0001",
                "user_code": "ABCD-1234",
                "verification_uri": format!("{base}/login/device"),
                "expires_in": 900,
                "interval": 0,
            }),
        ),
        ("POST", ["login", "oauth", "access_token"]) => {
            let form = req.form();
            match form.get("grant_type").map(String::as_str) {
                Some("urn:ietf:params:oauth:grant-type:device_code") => {
                    if st.device_pending > 0 {
                        st.device_pending -= 1;
                        (200, json!({ "error": "authorization_pending" }))
                    } else {
                        let (a, r) = st.issue_user();
                        (
                            200,
                            json!({ "access_token": a, "refresh_token": r, "expires_in": st.user_ttl_secs, "refresh_token_expires_in": 15_811_200, "token_type": "bearer", "scope": "" }),
                        )
                    }
                }
                Some("refresh_token") => {
                    let given = form.get("refresh_token").cloned().unwrap_or_default();
                    let secret_ok = form.get("client_secret") == Some(&st.client_secret);
                    if secret_ok && st.refresh_tokens.remove(&given) {
                        st.refreshes += 1;
                        let (a, r) = st.issue_user();
                        (
                            200,
                            json!({ "access_token": a, "refresh_token": r, "expires_in": st.user_ttl_secs, "refresh_token_expires_in": 15_811_200, "token_type": "bearer", "scope": "" }),
                        )
                    } else {
                        (
                            200,
                            json!({ "error": "bad_refresh_token", "error_description": "The refresh token passed is incorrect or expired." }),
                        )
                    }
                }
                _ => (200, json!({ "error": "unsupported_grant_type" })),
            }
        }
        _ => (404, error("Not Found", 404)),
    };
    drop(st);
    if status == 204 {
        return write_response(&mut stream, 204, &[], b"", now);
    }
    json_response(&mut stream, status, &body, now)
}

fn basic_password(req: &Req) -> Option<(String, String)> {
    let h = req.header("authorization")?;
    let b64 = h.strip_prefix("Basic ")?;
    let decoded = base64_decode(b64)?;
    let text = String::from_utf8(decoded).ok()?;
    let (u, p) = text.split_once(':')?;
    Some((u.to_owned(), p.to_owned()))
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes().filter(|c| *c != b'=') {
        let v = A.iter().position(|a| *a == c)? as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

fn git(
    stream: &mut TcpStream,
    shared: &Arc<Mutex<State>>,
    req: &Req,
    path: &str,
    query: &str,
) -> std::io::Result<()> {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let repo = format!("{}/{}", segs[0], segs[1].trim_end_matches(".git"));
    let (now, root, allowed) = {
        let mut st = shared.lock().unwrap();
        let now = st.now();
        let allowed = basic_password(req).is_some_and(|(_, token)| {
            let ok = live_token(&st, &token).is_some_and(|t| {
                t.kind == "user" || {
                    let inst = st
                        .installations
                        .iter()
                        .find(|i| Some(i.id) == t.installation);
                    inst.is_some_and(|i| {
                        i.login.eq_ignore_ascii_case(segs[0])
                            && t.repos.as_ref().is_none_or(|rs| {
                                rs.iter().any(|r| {
                                    r.eq_ignore_ascii_case(segs[1].trim_end_matches(".git"))
                                })
                            })
                    })
                }
            });
            if ok {
                st.git_auth.push((repo.clone(), token));
            }
            ok
        });
        (now, st.git_root.clone(), allowed)
    };
    if !allowed {
        return write_response(
            stream,
            401,
            &[("WWW-Authenticate", "Basic realm=\"fake\"".to_owned())],
            b"",
            now,
        );
    }
    let mut child = Command::new("git")
        .arg("http-backend")
        .env_clear()
        .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_PROJECT_ROOT", &root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("PATH_INFO", path)
        .env("QUERY_STRING", query)
        .env("REQUEST_METHOD", &req.method)
        .env(
            "CONTENT_TYPE",
            req.header("content-type").unwrap_or_default(),
        )
        .env("CONTENT_LENGTH", req.body.len().to_string())
        .env("REMOTE_USER", "x-access-token")
        .env("REMOTE_ADDR", "127.0.0.1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    child.stdin.take().unwrap().write_all(&req.body)?;
    let out = child.wait_with_output()?;
    let split = out
        .stdout
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| (i, 4))
        .or_else(|| {
            out.stdout
                .windows(2)
                .position(|w| w == b"\n\n")
                .map(|i| (i, 2))
        })
        .unwrap_or((out.stdout.len(), 0));
    let head = String::from_utf8_lossy(&out.stdout[..split.0]).into_owned();
    let body = &out.stdout[split.0 + split.1..];
    let mut status = 200;
    let mut headers = Vec::new();
    for line in head.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("status") {
                status = v
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(200);
            } else {
                headers.push((k.trim().to_owned(), v.trim().to_owned()));
            }
        }
    }
    let headers: Vec<(&str, String)> = headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();
    write_response(stream, status, &headers, body, now)
}
