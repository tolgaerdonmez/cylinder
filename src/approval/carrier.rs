//! Carries signed bytes to the hub and its answer back. It is trusted with nothing: whoever
//! answers, the box checks every object it gets. Every call has a time limit.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use futures::future::BoxFuture;

use crate::output::{CyError, CyResult};

/// How long a call may take that does not wait for the owner.
pub const TOTAL: Duration = Duration::from_secs(2);
/// How long connecting may take.
const CONNECT: Duration = Duration::from_secs(1);
/// What a waiting call may take on top of its wait.
pub const WAIT_EXTRA: Duration = Duration::from_secs(5);
/// The largest answer that is read.
const MAX_ANSWER: usize = 8 * 1024 * 1024;

/// How to call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// `GET`, without a body.
    Get,
    /// `POST`.
    Post,
    /// `PUT`.
    Put,
}

/// One call to the hub.
#[derive(Debug, Clone)]
pub struct Call {
    /// The method.
    pub method: Method,
    /// The path, starting with `/v1`.
    pub path: String,
    /// The JSON body.
    pub body: Vec<u8>,
    /// How long it may take, all addresses together.
    pub within: Duration,
}

/// Why a call gave no answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HubError {
    /// Nobody who speaks the protocol answered in time.
    #[error("the hub does not answer: {0}")]
    Away(String),
    /// The hub answered with an error.
    #[error("the hub refused: {message} ({code})")]
    Refused {
        /// Its error code (contract 5.2).
        code: String,
        /// Its message.
        message: String,
    },
}

/// The way to the hub.
pub trait Carrier: Send + Sync {
    /// Makes one call and returns the body of a successful answer.
    fn call(&self, call: Call) -> BoxFuture<'_, Result<Vec<u8>, HubError>>;
}

/// A hub base address (contract 5).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Address {
    Url(String),
    Socket(PathBuf),
}

/// Checks a hub address: `https://…`, `unix:<absolute path>`, or `http://` on loopback only.
///
/// # Errors
///
/// `approval.hub_url` for anything else.
pub fn check_url(url: &str) -> CyResult<()> {
    address(url).map(|_| ())
}

fn address(url: &str) -> CyResult<Address> {
    let bad = |why: &str| {
        CyError::new(
            "approval.hub_url",
            format!("`{url}` is not a hub address: {why}"),
        )
        .exit(crate::output::EXIT_USAGE)
        .hint("use `https://<host>[:port]`, `unix:<absolute path>` or `http://127.0.0.1:<port>`")
    };
    // The address goes into a signed roster, which holds no such characters; and the URL parser
    // would drop some of them.
    if super::request::clean(url) != url {
        return Err(bad("it holds control or direction characters"));
    }
    if let Some(path) = url.strip_prefix("unix:") {
        let path = PathBuf::from(path);
        return if path.is_absolute() {
            Ok(Address::Socket(path))
        } else {
            Err(bad("the socket path is not absolute"))
        };
    }
    let parsed = reqwest::Url::parse(url).map_err(|e| bad(&e.to_string()))?;
    let plain = parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none();
    if !plain {
        return Err(bad("it has more than a host, a port and a path"));
    }
    match (parsed.scheme(), parsed.host_str()) {
        ("https", Some(_)) | ("http", Some("127.0.0.1" | "[::1]" | "localhost")) => {}
        ("http", _) => return Err(bad("plain http is only for this machine")),
        _ => return Err(bad("unknown scheme")),
    }
    Ok(Address::Url(url.trim_end_matches('/').to_owned()))
}

/// The built-in carrier: HTTP to the first of the hub's addresses that answers.
#[derive(Debug, Clone)]
pub struct Http {
    addresses: Vec<Address>,
}

impl Http {
    /// A carrier for `urls`, in this order. Addresses this version cannot use are left out.
    #[must_use]
    pub fn new(urls: &[String]) -> Self {
        let mut addresses: Vec<Address> = Vec::new();
        for address in urls.iter().filter_map(|u| address(u).ok()) {
            if !addresses.contains(&address) {
                addresses.push(address);
            }
        }
        Self { addresses }
    }
}

impl Carrier for Http {
    fn call(&self, call: Call) -> BoxFuture<'_, Result<Vec<u8>, HubError>> {
        Box::pin(async move {
            let end = Instant::now() + call.within;
            let mut last = HubError::Away("no usable address".to_owned());
            for address in &self.addresses {
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                match tokio::time::timeout(left, send(address, &call, left)).await {
                    Ok(Err(e @ HubError::Away(_))) => last = e,
                    Ok(answer) => return answer,
                    Err(_) => last = HubError::Away("no answer in time".to_owned()),
                }
            }
            Err(last)
        })
    }
}

async fn send(address: &Address, call: &Call, within: Duration) -> Result<Vec<u8>, HubError> {
    let away = |e: reqwest::Error| HubError::Away(e.without_url().to_string());
    let builder = reqwest::Client::builder()
        .user_agent(concat!("cylinder/", env!("CARGO_PKG_VERSION")))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT.min(within))
        .timeout(within);
    let (builder, base) = match address {
        Address::Url(url) => (builder, url.clone()),
        Address::Socket(path) => (
            builder.unix_socket(path.clone()),
            "http://localhost".to_owned(),
        ),
    };
    let client = builder.build().map_err(away)?;
    let url = format!("{base}{}", call.path);
    let request = match call.method {
        Method::Get => client.get(url),
        Method::Post => client.post(url).body(call.body.clone()),
        Method::Put => client.put(url).body(call.body.clone()),
    };
    let mut response = request
        .header("content-type", "application/json")
        .send()
        .await
        .map_err(away)?;
    let ok = response.status().is_success();
    let status = response.status();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(away)? {
        if body.len() + chunk.len() > MAX_ANSWER {
            return Err(HubError::Away("the answer is too large".to_owned()));
        }
        body.extend_from_slice(&chunk);
    }
    if ok {
        return Ok(body);
    }
    // A proxy in front of a hub that is down answers for it, without the hub's error form.
    let error = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or_default();
    let text = |key: &str| {
        error["error"][key].as_str().map(|s| {
            super::request::clean(s)
                .chars()
                .take(200)
                .collect::<String>()
        })
    };
    Err(match text("code") {
        Some(code) => HubError::Refused {
            code,
            message: text("message").unwrap_or_default(),
        },
        None => HubError::Away(format!("HTTP {status}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_addresses() {
        for good in [
            "https://mac.example.ts.net:8443",
            "https://mac.example.ts.net/hub/",
            "unix:/run/cy hub.sock",
            "http://127.0.0.1:7717",
            "http://[::1]:7717",
        ] {
            check_url(good).unwrap();
        }
        for bad in [
            "",
            "mac.example.ts.net",
            "http://mac.example.ts.net",
            "http://127.0.0.1.example.com",
            "https://user:pw@mac.example.ts.net",
            "https://mac.example.ts.net/?a=b",
            "unix:relative",
            "https://mac.example\n.ts.net",
            "unix:/a\u{202e}b",
            "file:///etc/passwd",
        ] {
            assert_eq!(
                check_url(bad).unwrap_err().code,
                "approval.hub_url",
                "{bad}"
            );
        }
    }
}
