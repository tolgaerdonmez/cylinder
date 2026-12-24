//! Getting this box's App and user token into the root store: import of existing credentials,
//! device-flow login (once per box) and the manifest setup flow (H-2, H-9).
//!
//! No browser is launched unless stdin is a terminal and `--open` was given (C-5).

use std::fmt::Write as _;
use std::io::IsTerminal as _;
use std::path::Path;

use reqwest::Method;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::api::{Api, Auth, Response};
use crate::app::App;
use crate::boxes;
use crate::clock::{HOUR, rfc3339};
use crate::fsutil;
use crate::host::Host;
use crate::output::{self, CyError, CyResult, Report};
use crate::privileged::signed::{Action, Receive, RotateKey};
use crate::redact::Secret;
use crate::rootstore::{AppInfo, AppRecord, UserToken};
use cylinder_core::Cause;

const PLUGIN: &str = "github-app";

/// A headless box the owner's machine works for over SSH (H-2, H-5): what it gets is signed with
/// the owner key and sent to the box's `cy-priv`; nothing of it is stored here.
pub struct Remote {
    /// The box's SSH host.
    pub host: String,
    /// The owner signing key.
    pub key: ed25519_dalek::SigningKey,
}

fn check_remote_box(box_name: &str) -> CyResult<()> {
    crate::secrets::check_box(box_name).map_err(|e| CyError::new("github.bad_box", e.to_string()))
}

/// Sends a signed action to the remote box.
async fn send(app: &App, remote: &Remote, box_name: &str, action: Action) -> CyResult<Report> {
    let host = Host::start(app).await?;
    let answer = boxes::service(&host)
        .and_then(|b| boxes::send(app, &b, &remote.key, box_name, &remote.host, action));
    host.stop().await;
    answer
}

/// The registry entry of a remote box with its App, for login and rotation.
fn remote_app(app: &App, box_name: &str) -> CyResult<(boxes::Entry, AppInfo)> {
    let missing = || {
        CyError::new(
            "github.not_imported",
            format!("this machine knows no GitHub App for box `{box_name}`"),
        )
        .hint(format!(
            "run `cy github setup --box {box_name} --ssh <host>` first"
        ))
    };
    let journal = app.journal()?;
    let entry = boxes::get(&journal, box_name)?.ok_or_else(missing)?;
    let info = entry.app.clone().ok_or_else(missing)?;
    Ok((entry, info))
}

/// Checks with GitHub that `key_pem` signs for the App `client_id` (`GET /app` answers with
/// `app_id`).
///
/// # Errors
///
/// `github.rotate` when GitHub does not accept it.
pub async fn key_accepted(
    api: &Api,
    client_id: &str,
    app_id: u64,
    slug: &str,
    key_pem: &Secret,
    now_secs: i64,
) -> CyResult<()> {
    let jwt = crate::rootstore::sign_jwt(key_pem, client_id, now_secs)?;
    let resp = api
        .rest(Method::GET, "/app", &Auth::Bearer(&jwt), None)
        .await?;
    if resp.ok() && resp.body["id"].as_u64() == Some(app_id) {
        return Ok(());
    }
    Err(CyError::new(
        "github.rotate",
        format!(
            "GitHub does not accept the new key for App `{slug}` ({} {}); the stored key is \
             unchanged",
            resp.status.as_u16(),
            resp.message()
        ),
    )
    .hint("generate a new private key on the App's settings page and pass that file"))
}

/// Opens `url` in a browser only when asked and stdin is a terminal. Returns whether it did.
#[must_use]
pub fn open_browser(url: &str, open: bool) -> bool {
    if !open || !std::io::stdin().is_terminal() {
        return false;
    }
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A user token from an OAuth token response (`expires_in` and friends are seconds).
///
/// # Errors
///
/// `github.oauth` when the response is an OAuth error or has no access token.
pub fn token_from(resp: &Response, now_ms: i64, login: Option<String>) -> CyResult<UserToken> {
    token_from_json(&resp.body, now_ms, login)
}

fn token_from_json(body: &Value, now_ms: i64, login: Option<String>) -> CyResult<UserToken> {
    if let Some(error) = body.get("error").and_then(Value::as_str) {
        let description = body
            .get("error_description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        return Err(CyError::new(
            "github.oauth",
            format!("GitHub refused the token request: {error} {description}"),
        ));
    }
    let access = body
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CyError::new("github.oauth", "the token response has no access token"))?;
    let secs = |key: &str| body.get(key).and_then(Value::as_i64);
    Ok(UserToken {
        access_token: Secret::new(access),
        // GitHub App user tokens last 8 h unless the App opted out of expiry.
        expires_at: now_ms + secs("expires_in").map_or(8 * HOUR, |s| s * 1000),
        refresh_token: body
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(Secret::new),
        refresh_expires_at: secs("refresh_token_expires_in").map(|s| now_ms + s * 1000),
        login,
        stored_at: now_ms,
    })
}

fn read_json(path: &Path, what: &str) -> CyResult<Value> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| CyError::new("github.import", format!("{what} {}: {e}", path.display())))?;
    serde_json::from_str(&text).map_err(|e| {
        CyError::new(
            "github.import",
            format!("{what} {} is not JSON: {e}", path.display()),
        )
    })
}

fn audit(app: &App, action: &str, subject: &str, data: &Value) -> CyResult<()> {
    app.journal()?
        .store()
        .write(|tx| tx.audit(&Cause::new(PLUGIN), action, subject, data))?;
    Ok(())
}

fn check_box(app: &App, box_name: &str) -> CyResult<()> {
    cylinder_core::Name::new(box_name)
        .map_err(|e| CyError::new("github.bad_box", e.to_string()))?;
    if let Some(configured) = &app.config.box_name
        && configured != box_name
    {
        return Err(CyError::new(
            "github.wrong_box",
            format!("this box is `{configured}` in cylinder.toml, not `{box_name}`"),
        )
        .hint("each box keeps only its own App; run this on the box it belongs to"));
    }
    Ok(())
}

/// `cy github import`: stores an existing App (metadata JSON and PEM key) and optionally its
/// device-flow user token in the root store. The source files are only read.
///
/// # Errors
///
/// Unreadable or invalid files, another box's name, or a different App already stored.
pub fn import(
    app: &App,
    box_name: &str,
    metadata: &Path,
    key: &Path,
    user_token: Option<&Path>,
    force: bool,
) -> CyResult<Report> {
    check_box(app, box_name)?;
    let meta = read_json(metadata, "metadata")?;
    let field = |k: &str| {
        meta.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| CyError::new("github.import", format!("metadata has no `{k}`")))
    };
    let app_id = meta
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| CyError::new("github.import", "metadata has no numeric `id`"))?;
    let client_secret = Secret::new(field("client_secret")?);
    let key_text = std::fs::read_to_string(key)
        .map_err(|e| CyError::new("github.import", format!("key {}: {e}", key.display())))?;
    let key_pem = Secret::new(key_text.trim().to_owned() + "\n");
    jsonwebtoken::EncodingKey::from_rsa_pem(key_pem.expose().as_bytes()).map_err(|e| {
        CyError::new(
            "github.import",
            format!("key {} is not an RSA PEM key: {e}", key.display()),
        )
    })?;
    let store = app.rootstore();
    if let Some(existing) = store.app()?
        && existing.app_id != app_id
        && !force
    {
        return Err(CyError::new(
            "github.import",
            format!(
                "this box already has App `{}` ({})",
                existing.slug, existing.app_id
            ),
        )
        .hint("pass --force to replace it"));
    }
    let now = app.clock.now_ms();
    let record = AppRecord {
        box_name: box_name.to_owned(),
        app_id,
        slug: field("slug")?,
        client_id: field("client_id")?,
        html_url: meta
            .get("html_url")
            .and_then(Value::as_str)
            .map(str::to_owned),
        client_secret,
        key_pem,
        stored_at: now,
    };
    let user = match user_token {
        None => None,
        Some(path) => {
            let body = read_json(path, "user token")?;
            // `obtained_at` (unix seconds) says when the token was issued; else the file's age.
            let obtained = body
                .get("obtained_at")
                .and_then(Value::as_i64)
                .map(|s| s * 1000)
                .or_else(|| {
                    std::fs::metadata(path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .and_then(|d| i64::try_from(d.as_millis()).ok())
                })
                .unwrap_or(now);
            let mut token = token_from_json(&body, obtained, None)?;
            token.stored_at = now;
            Some(token)
        }
    };
    store.put_app(&record)?;
    if let Some(user) = &user {
        store.put_user(user)?;
    }
    audit(
        app,
        "github.import",
        box_name,
        &json!({ "app_id": app_id, "slug": record.slug, "user_token": user.is_some() }),
    )?;
    let data = json!({
        "box": box_name,
        "app_id": app_id,
        "slug": record.slug,
        "client_id": record.client_id,
        "user_token_expires_at": user.as_ref().map(|u| rfc3339(u.expires_at)),
    });
    let mut text = format!(
        "imported App `{}` ({app_id}) for box `{box_name}` into {}",
        record.slug,
        crate::rootstore::dir_of(&app.state_dir).display()
    );
    if let Some(u) = &user {
        let _ = write!(text, "\nuser token valid until {}", rfc3339(u.expires_at));
    }
    Ok(Report::ok(data, text))
}

/// `cy github status`: what this box holds, without any secret.
///
/// # Errors
///
/// A refused root store file.
pub fn status(app: &App) -> CyResult<Report> {
    let store = app.rootstore();
    let info = store.app()?;
    let user = store.user()?;
    let cfg = app.github_config()?;
    let now = app.clock.now_ms();
    let data = json!({
        "box": app.box_name().ok(),
        "mode": cfg.mode.to_string(),
        "app": info,
        "user_token": user.as_ref().map(|u| json!({
            "expires_at": rfc3339(u.expires_at),
            "expired": u.expires_at <= now,
            "refreshable": u.refresh_token.is_some()
                && u.refresh_expires_at.is_none_or(|r| r > now),
            "login": u.login,
        })),
        "accounts": cfg.accounts,
    });
    let mut text = String::new();
    match &info {
        Some(a) => {
            let _ = writeln!(
                text,
                "App: {} ({}) for box `{}`",
                a.slug, a.app_id, a.box_name
            );
        }
        None => text.push_str("App: none (run `cy github import` or `cy github setup`)\n"),
    }
    match &user {
        Some(u) => {
            let _ = writeln!(
                text,
                "user token: valid until {}{}",
                rfc3339(u.expires_at),
                if u.expires_at <= now {
                    " (expired)"
                } else {
                    ""
                }
            );
        }
        None => text.push_str("user token: none (run `cy github login`)\n"),
    }
    let _ = write!(text, "mode: {}", cfg.mode);
    Ok(Report::ok(data, text))
}

/// The OAuth device flow for the App `client_id`: prints the code, waits for the owner and
/// returns the user token with the developer's login.
async fn device_flow(app: &App, api: &Api, client_id: &str, open: bool) -> CyResult<UserToken> {
    let code = api
        .oauth(
            "/login/device/code",
            &Auth::None,
            &[("client_id", client_id)],
        )
        .await?
        .check("github.oauth", "starting the device flow")?;
    let field = |k: &str| code.body[k].as_str().unwrap_or_default().to_owned();
    let device_code = Secret::new(field("device_code"));
    let user_code = field("user_code");
    let uri = field("verification_uri");
    let mut interval = code.body["interval"].as_u64().unwrap_or(5);
    let deadline = app.clock.now_ms()
        + i64::try_from(code.body["expires_in"].as_u64().unwrap_or(900)).unwrap_or(900) * 1000;
    output::errln(&format!("open {uri} and enter the code {user_code}"));
    let _ = open_browser(&uri, open);
    // The device flow is GitHub's OAuth protocol: wait for the owner to enter the code.
    let token = loop {
        tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
        if app.clock.now_ms() > deadline {
            return Err(CyError::new("github.oauth", "the device code expired"));
        }
        let resp = api
            .oauth(
                "/login/oauth/access_token",
                &Auth::None,
                &[
                    ("client_id", client_id),
                    ("device_code", device_code.expose()),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ],
            )
            .await?;
        match resp.body.get("error").and_then(Value::as_str) {
            Some("authorization_pending") => {}
            Some("slow_down") => interval += 5,
            _ => break token_from(&resp, app.clock.now_ms(), None)?,
        }
    };
    let me = api
        .rest(
            Method::GET,
            "/user",
            &Auth::Token(&token.access_token),
            None,
        )
        .await?;
    let mut token = token;
    token.login = me.body["login"].as_str().map(str::to_owned);
    Ok(token)
}

/// `cy github login`: the OAuth device flow with this box's App, once per box. For a remote box
/// the flow runs here and the token goes to the box over SSH; nothing of it is stored here.
///
/// # Errors
///
/// No App, an existing user token without `--force`, or a refused or expired code.
pub async fn login(
    app: &App,
    box_name: &str,
    open: bool,
    force: bool,
    remote: Option<Remote>,
) -> CyResult<Report> {
    let cfg = app.github_config()?;
    let api = Api::new(&cfg.api_url, &cfg.web_url);
    if let Some(remote) = remote {
        check_remote_box(box_name)?;
        let (_, info) = remote_app(app, box_name)?;
        let token = device_flow(app, &api, &info.client_id, open).await?;
        let login = token.login.clone();
        let expires_at = token.expires_at;
        send(
            app,
            &remote,
            box_name,
            Action::Receive(Box::new(Receive {
                user_token: Some(token),
                ..Receive::default()
            })),
        )
        .await?;
        audit(
            app,
            "github.login",
            box_name,
            &json!({ "login": login, "token_type": "user-to-server", "host": remote.host }),
        )?;
        return Ok(Report::ok(
            json!({ "box": box_name, "login": login, "expires_at": rfc3339(expires_at), "host": remote.host }),
            format!(
                "logged in as {} via {} for box `{box_name}`; the token is on the box only",
                login.as_deref().unwrap_or("?"),
                info.slug
            ),
        ));
    }
    check_box(app, box_name)?;
    let store = app.rootstore();
    let info = store.app_for(box_name)?;
    if store.user()?.is_some() && !force {
        return Err(CyError::new(
            "github.already_logged_in",
            format!("box `{box_name}` already has a user token"),
        )
        .hint("the device flow runs once per box; pass --force to replace the token"));
    }
    let token = device_flow(app, &api, &info.client_id, open).await?;
    store.put_user(&token)?;
    audit(
        app,
        "github.login",
        box_name,
        &json!({ "login": token.login, "token_type": "user-to-server" }),
    )?;
    Ok(Report::ok(
        json!({ "box": box_name, "login": token.login, "expires_at": rfc3339(token.expires_at) }),
        format!(
            "logged in as {} via {}; token valid until {}",
            token.login.as_deref().unwrap_or("?"),
            info.slug,
            rfc3339(token.expires_at)
        ),
    ))
}

/// `cy github rotate`: installs a new private key for a box's App - on this box, or over SSH on
/// a remote one - after GitHub accepts it, then removes the `.pem` file it was read from (H-6).
///
/// # Errors
///
/// An unreadable or invalid key, no App for the box, or GitHub refusing the key.
pub async fn rotate(
    app: &App,
    box_name: &str,
    key_path: &Path,
    remote: Option<Remote>,
) -> CyResult<Report> {
    let text = std::fs::read_to_string(key_path)
        .map_err(|e| CyError::new("github.rotate", format!("key {}: {e}", key_path.display())))?;
    let key_pem = Secret::new(text.trim().to_owned() + "\n");
    drop(text);
    crate::rootstore::check_key(&key_pem)?;
    let cfg = app.github_config()?;
    let (info, host) = if let Some(remote) = remote {
        {
            check_remote_box(box_name)?;
            let (_, info) = remote_app(app, box_name)?;
            send(
                app,
                &remote,
                box_name,
                Action::RotateKey(Box::new(RotateKey {
                    app_id: info.app_id,
                    key_pem,
                })),
            )
            .await?;
            (info, Some(remote.host))
        }
    } else {
        {
            check_box(app, box_name)?;
            let store = app.rootstore();
            let info = store.app_for(box_name)?;
            let api = Api::new(&cfg.api_url, &cfg.web_url);
            key_accepted(
                &api,
                &info.client_id,
                info.app_id,
                &info.slug,
                &key_pem,
                app.clock.now_ms().div_euclid(1000),
            )
            .await?;
            store.replace_key(box_name, key_pem, app.clock.now_ms())?;
            (info, None)
        }
    };
    let removed = std::fs::remove_file(key_path).is_ok();
    let page = format!(
        "{}/settings/apps/{}",
        cfg.web_url.trim_end_matches('/'),
        info.slug
    );
    audit(
        app,
        "github.rotate",
        box_name,
        &json!({ "app_id": info.app_id, "host": host, "key_file_removed": removed }),
    )?;
    let mut text = format!(
        "box `{box_name}` now signs with the new key of App `{}`\n\
         delete the old private key under Private keys on {page}",
        info.slug
    );
    if !removed {
        let _ = write!(
            text,
            "\ncould not remove {}; delete it yourself",
            key_path.display()
        );
    }
    Ok(Report::ok(
        json!({
            "box": box_name,
            "app_id": info.app_id,
            "slug": info.slug,
            "host": host,
            "rotated": true,
            "key_file_removed": removed,
            "delete_old_key_at": page,
        }),
        text,
    ))
}

fn manifest(name: &str, web_url: &str, redirect: &str) -> Value {
    json!({
        "name": name,
        "url": web_url,
        "hook_attributes": { "url": web_url, "active": false },
        "redirect_url": redirect,
        "public": true,
        "default_permissions": {
            "contents": "write",
            "pull_requests": "write",
            "issues": "write",
            "metadata": "read",
            "workflows": "write"
        },
        "default_events": []
    })
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

async fn respond(stream: &mut tokio::net::TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn query_param(target: &str, key: &str) -> Option<String> {
    let query = target.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == key).then(|| v.to_owned())
    })
}

/// `cy github setup`: serves a local page that submits this box's App manifest to GitHub,
/// receives the redirect and stores the converted App. Prints the URL to open.
///
/// # Errors
///
/// No owner login, a local bind error, a wrong state or a failed conversion.
#[expect(
    clippy::too_many_lines,
    reason = "one linear flow: page, redirect, conversion, storage"
)]
pub async fn setup(
    app: &App,
    box_name: &str,
    org: Option<&str>,
    open: bool,
    port: u16,
    remote: Option<Remote>,
) -> CyResult<Report> {
    match &remote {
        Some(_) => check_remote_box(box_name)?,
        None => check_box(app, box_name)?,
    }
    let cfg = app.github_config()?;
    let owner = cfg.owner.clone().ok_or_else(|| {
        CyError::new("github.no_owner", "the App name needs your GitHub login")
            .hint("set owner = \"<login>\" in [plugins.github-app.config]")
    })?;
    let name = format!("{owner}-{box_name}");
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| CyError::new("github.setup", format!("cannot listen on 127.0.0.1: {e}")))?;
    let local = listener.local_addr().map_err(CyError::internal)?;
    let base = format!("http://{local}");
    let state = fsutil::random_hex(16);
    let target = match org {
        Some(org) => format!(
            "{}/organizations/{org}/settings/apps/new?state={state}",
            cfg.web_url
        ),
        None => format!("{}/settings/apps/new?state={state}", cfg.web_url),
    };
    let manifest = manifest(&name, &cfg.web_url, &format!("{base}/callback"));
    let page = format!(
        "<!doctype html><title>cylinder setup</title><form id=f method=post action=\"{}\">\
         <input type=hidden name=manifest value=\"{}\"><button>Create {}</button></form>\
         <script>document.getElementById('f').submit()</script>",
        html_escape(&target),
        html_escape(&manifest.to_string()),
        html_escape(&name)
    );
    output::errln(&format!("open {base}/ to create the GitHub App `{name}`"));
    let _ = open_browser(&format!("{base}/"), open);
    let api = Api::new(&cfg.api_url, &cfg.web_url);
    loop {
        let (mut stream, _) = listener.accept().await.map_err(CyError::internal)?;
        let mut buf = vec![0u8; 8192];
        let n = stream.read(&mut buf).await.unwrap_or(0);
        let head = String::from_utf8_lossy(&buf[..n]).into_owned();
        let target = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .unwrap_or("/")
            .to_owned();
        if !target.starts_with("/callback") {
            respond(&mut stream, "200 OK", &page).await;
            continue;
        }
        if query_param(&target, "state").as_deref() != Some(state.as_str()) {
            respond(&mut stream, "400 Bad Request", "state mismatch").await;
            return Err(CyError::new(
                "github.setup",
                "the redirect's state does not match",
            ));
        }
        let Some(code) = query_param(&target, "code").filter(|c| {
            c.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        }) else {
            respond(&mut stream, "400 Bad Request", "no code").await;
            return Err(CyError::new("github.setup", "the redirect has no code"));
        };
        let conv = api
            .rest(
                Method::POST,
                &format!("/app-manifests/{code}/conversions"),
                &Auth::None,
                None,
            )
            .await?
            .check("github.setup", "converting the manifest")?;
        let s = |k: &str| conv.body[k].as_str().unwrap_or_default().to_owned();
        let pem = Secret::new(s("pem"));
        jsonwebtoken::EncodingKey::from_rsa_pem(pem.expose().as_bytes()).map_err(|e| {
            CyError::new(
                "github.setup",
                format!("GitHub returned an unusable key: {e}"),
            )
        })?;
        let record = AppRecord {
            box_name: box_name.to_owned(),
            app_id: conv.body["id"].as_u64().unwrap_or_default(),
            slug: s("slug"),
            client_id: s("client_id"),
            html_url: Some(s("html_url")),
            client_secret: Secret::new(s("client_secret")),
            key_pem: pem,
            stored_at: app.clock.now_ms(),
        };
        let install = format!("{}/installations/new", s("html_url"));
        if let Some(remote) = &remote {
            let info = AppInfo {
                box_name: record.box_name.clone(),
                app_id: record.app_id,
                slug: record.slug.clone(),
                client_id: record.client_id.clone(),
                html_url: record.html_url.clone(),
            };
            let sent = send(
                app,
                remote,
                box_name,
                Action::Receive(Box::new(Receive {
                    app: Some(record),
                    passphrase_hash: app.rootstore().passphrase_hash()?,
                    ..Receive::default()
                })),
            )
            .await;
            let answer = match sent {
                Ok(answer) => answer,
                Err(e) => {
                    respond(
                        &mut stream,
                        "500 Internal Server Error",
                        "the App was created but could not be stored on the box; see the terminal",
                    )
                    .await;
                    return Err(e);
                }
            };
            boxes::put(
                &*app.journal()?,
                &boxes::Entry {
                    name: box_name.to_owned(),
                    host: remote.host.clone(),
                    recipient: answer.json["recipient"].as_str().map(str::to_owned),
                    app: Some(info.clone()),
                },
                "box.app",
                app.clock.now_ms(),
            )?;
            audit(
                app,
                "github.setup",
                box_name,
                &json!({ "app_id": info.app_id, "slug": info.slug, "host": remote.host }),
            )?;
            respond(
                &mut stream,
                "200 OK",
                &format!(
                    "<!doctype html><p>App {} created and stored on box {}. Install it: <a href=\"{}\">{}</a></p>",
                    html_escape(&info.slug),
                    html_escape(box_name),
                    html_escape(&install),
                    html_escape(&install)
                ),
            )
            .await;
            return Ok(Report::ok(
                json!({ "box": box_name, "host": remote.host, "app_id": info.app_id, "slug": info.slug, "install_url": install }),
                format!(
                    "created App `{}` ({}) and stored it on box `{box_name}` over SSH (nothing kept here); \
                     install it on each account: {install}\n\
                     then enable the device flow in the App settings and run \
                     `cy github login --box {box_name} --ssh {}`",
                    info.slug, info.app_id, remote.host
                ),
            ));
        }
        app.rootstore().put_app(&record)?;
        audit(
            app,
            "github.setup",
            box_name,
            &json!({ "app_id": record.app_id, "slug": record.slug }),
        )?;
        respond(
            &mut stream,
            "200 OK",
            &format!(
                "<!doctype html><p>App {} created. Install it: <a href=\"{}\">{}</a></p>",
                html_escape(&record.slug),
                html_escape(&install),
                html_escape(&install)
            ),
        )
        .await;
        return Ok(Report::ok(
            json!({ "box": box_name, "app_id": record.app_id, "slug": record.slug, "install_url": install }),
            format!(
                "created App `{}` ({}); install it on each account: {install}\n\
                 then enable the device flow in the App settings and run `cy github login --box {box_name}`",
                record.slug, record.app_id
            ),
        ));
    }
}
