//! A small GitHub REST and OAuth client.
//!
//! Requests carry `Accept: application/vnd.github+json` and the API version header. Every
//! response records GitHub's `Date` (for clock skew) and `x-ratelimit-remaining`. Errors keep
//! GitHub's `message` (whose `status` field is a string) and never include request credentials.

use std::sync::OnceLock;

use reqwest::{Method, StatusCode};
use serde_json::Value;

use crate::clock::parse_http_date;
use crate::output::CyError;
use crate::redact::Secret;

const API_VERSION: &str = "2022-11-28";

/// A response.
#[derive(Debug, Clone)]
pub struct Response {
    /// HTTP status.
    pub status: StatusCode,
    /// The JSON body (`null` when empty or not JSON).
    pub body: Value,
    /// GitHub's clock, from the `Date` header (unix ms).
    pub date: Option<i64>,
    /// `x-ratelimit-remaining`.
    pub ratelimit_remaining: Option<u64>,
}

impl Response {
    /// GitHub's error message, if any.
    #[must_use]
    pub fn message(&self) -> String {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    /// Whether the status is 2xx.
    #[must_use]
    pub fn ok(&self) -> bool {
        self.status.is_success()
    }

    /// Turns a non-2xx response into an error with `code`.
    ///
    /// # Errors
    ///
    /// The response itself when it is not 2xx.
    pub fn check(self, code: &'static str, what: &str) -> Result<Self, CyError> {
        if self.ok() {
            Ok(self)
        } else {
            Err(CyError::new(
                code,
                format!(
                    "{what}: GitHub answered {} {}",
                    self.status.as_u16(),
                    self.message()
                ),
            ))
        }
    }

    /// Whether GitHub refused an App JWT for its time claims.
    #[must_use]
    pub fn jwt_time_error(&self) -> bool {
        let m = self.message();
        self.status == StatusCode::UNAUTHORIZED
            && (m.contains("'Issued at'")
                || m.contains("'Expiration time'")
                || m.contains("iat")
                || m.contains("exp claim"))
    }
}

/// How a request authenticates.
pub enum Auth<'a> {
    /// No credentials.
    None,
    /// `Authorization: Bearer <jwt>` (App JWT).
    Bearer(&'a Secret),
    /// `Authorization: token <token>` (installation or user token).
    Token(&'a Secret),
    /// HTTP Basic (OAuth client id and secret).
    Basic(&'a str, &'a Secret),
}

/// The client: one REST base URL and one web (OAuth) base URL.
pub struct Api {
    rest_base: String,
    web_base: String,
    client: OnceLock<reqwest::Client>,
}

impl std::fmt::Debug for Api {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Api")
            .field("rest_base", &self.rest_base)
            .field("web_base", &self.web_base)
            .finish_non_exhaustive()
    }
}

fn transport(e: &reqwest::Error) -> CyError {
    // reqwest errors carry the URL, never the credentials.
    CyError::new("github.unreachable", format!("GitHub request failed: {e}"))
        .hint("check the network and the configured api_url/web_url")
}

impl Api {
    /// A client for `api_url` (REST) and `web_url` (OAuth, manifest pages).
    #[must_use]
    pub fn new(api_url: &str, web_url: &str) -> Self {
        Self {
            rest_base: api_url.trim_end_matches('/').to_owned(),
            web_base: web_url.trim_end_matches('/').to_owned(),
            client: OnceLock::new(),
        }
    }

    /// The REST base URL.
    #[must_use]
    pub fn api_url(&self) -> &str {
        &self.rest_base
    }

    /// The web base URL.
    #[must_use]
    pub fn web_url(&self) -> &str {
        &self.web_base
    }

    fn client(&self) -> &reqwest::Client {
        self.client.get_or_init(|| {
            let builder = reqwest::Client::builder()
                .user_agent(concat!("cylinder/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(30));
            // Under `cy-priv` no proxy comes from the caller's environment.
            let builder = if crate::privileged::active().is_some() {
                builder.no_proxy()
            } else {
                builder
            };
            builder.build().unwrap_or_default()
        })
    }

    async fn send(
        &self,
        method: Method,
        url: String,
        auth: &Auth<'_>,
        body: Option<&Value>,
        form: Option<&[(&str, &str)]>,
    ) -> Result<Response, CyError> {
        let mut req = self
            .client()
            .request(method, url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", API_VERSION);
        req = match auth {
            Auth::None => req,
            Auth::Bearer(jwt) => req.bearer_auth(jwt.expose()),
            Auth::Token(token) => req.header("Authorization", format!("token {}", token.expose())),
            Auth::Basic(user, password) => req.basic_auth(user, Some(password.expose())),
        };
        if let Some(body) = body {
            req = req.json(body);
        }
        if let Some(form) = form {
            req = req.header("Accept", "application/json").form(form);
        }
        let resp = req.send().await.map_err(|e| transport(&e))?;
        let status = resp.status();
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let date = header("date").as_deref().and_then(parse_http_date);
        let ratelimit_remaining = header("x-ratelimit-remaining").and_then(|v| v.parse().ok());
        let bytes = resp.bytes().await.map_err(|e| transport(&e))?;
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Ok(Response {
            status,
            body,
            date,
            ratelimit_remaining,
        })
    }

    /// A REST call to `path` (starting with `/`).
    ///
    /// # Errors
    ///
    /// A transport error; HTTP errors are returned as responses.
    pub async fn rest(
        &self,
        method: Method,
        path: &str,
        auth: &Auth<'_>,
        body: Option<&Value>,
    ) -> Result<Response, CyError> {
        self.send(
            method,
            format!("{}{path}", self.rest_base),
            auth,
            body,
            None,
        )
        .await
    }

    /// A form POST to the web host (OAuth endpoints), answered as JSON.
    ///
    /// # Errors
    ///
    /// A transport error; HTTP errors are returned as responses.
    pub async fn oauth(
        &self,
        path: &str,
        auth: &Auth<'_>,
        form: &[(&str, &str)],
    ) -> Result<Response, CyError> {
        self.send(
            Method::POST,
            format!("{}{path}", self.web_base),
            auth,
            None,
            Some(form),
        )
        .await
    }
}
