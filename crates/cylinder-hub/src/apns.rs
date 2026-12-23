//! Sends pushes to Apple (APNs): the team's key, the token signed with it, and what an answer
//! means. It knows no request. **Nothing here puts a device token or a push into a log line**, so
//! an error of the HTTP client, which names the address with the token in it, is never printed.

use std::fmt;
use std::io::Read as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::header::HeaderValue;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Apple wants a new token between 20 and 60 minutes after the last one.
const TOKEN_S: i64 = 50 * 60;
const TOKEN_MIN_S: i64 = 20 * 60;
const TIMEOUT: Duration = Duration::from_secs(10);
/// Apple's key files have about 250 bytes.
const MAX_KEY_FILE: u64 = 4096;
const MAX_COLLAPSE_ID: usize = 64;

/// Which of Apple's two services a device token belongs to: `sandbox` for an app with development
/// signing, `production` for every other one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Environment {
    /// Development signing.
    Sandbox,
    /// Distribution signing.
    Production,
}

impl Environment {
    /// Its name in the contract.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Sandbox => "sandbox",
            Self::Production => "production",
        }
    }

    fn server(self) -> &'static str {
        match self {
            Self::Sandbox => "https://api.sandbox.push.apple.com",
            Self::Production => "https://api.push.apple.com",
        }
    }
}

/// Where the keys are. The same file may serve both environments.
#[derive(Debug, Clone)]
pub struct Config {
    /// The ten characters of the Apple team.
    pub team: String,
    /// The key file for `sandbox`.
    pub sandbox: Option<PathBuf>,
    /// The key file for `production`.
    pub production: Option<PathBuf>,
    /// A stand-in on this machine instead of Apple, for tests.
    pub server: Option<String>,
}

/// One key. Its private part never leaves this struct.
struct Key {
    id: String,
    private: EncodingKey,
    /// The provider token and when it was made, in seconds.
    token: Mutex<Option<(i64, String)>>,
    /// Apple did not take it the last time.
    refused: AtomicBool,
    /// The last thing that went wrong with it, so that it is logged once.
    trouble: Mutex<Option<String>>,
}

impl Key {
    /// Reads Apple's `AuthKey_<key id>.p8`. Only its owner may be able to read the file.
    fn read(path: &Path) -> Result<Self, String> {
        let id = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("AuthKey_")?.strip_suffix(".p8"))
            .filter(|id| is_apple_id(id))
            .ok_or("keep the name Apple gave the file, AuthKey_<key id>.p8: the key id is read from it")?;
        let mut file = std::fs::File::options()
            .read(true)
            // A pipe must not hold up the start.
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
            .open(path)
            .map_err(|e| e.to_string())?;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.len() > MAX_KEY_FILE {
            return Err("that is not a key file".to_owned());
        }
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err("others can read the key; make it yours alone with `chmod 600`".to_owned());
        }
        let mut pem = Vec::new();
        file.read_to_end(&mut pem).map_err(|e| e.to_string())?;
        // The error of the parser is not shown: nobody promises that it quotes nothing.
        let private = EncodingKey::from_ec_pem(&pem).map_err(|_| "that is not an APNs key")?;
        let new = Self {
            id: id.to_owned(),
            private,
            token: Mutex::new(None),
            refused: AtomicBool::new(false),
            trouble: Mutex::new(None),
        };
        // Some other kind of key would only fail here.
        new.sign("", 0).map_err(|()| "that is not an APNs key")?;
        Ok(new)
    }

    fn sign(&self, team: &str, now_s: i64) -> Result<String, ()> {
        let mut header = Header::new(Algorithm::ES256);
        header.typ = None;
        header.kid = Some(self.id.clone());
        let claims = json!({ "iss": team, "iat": now_s });
        jsonwebtoken::encode(&header, &claims, &self.private).map_err(|_| ())
    }

    fn token(&self, team: &str, now_s: i64) -> Result<String, ()> {
        let mut held = self.token.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, token)) = &*held
            && (0..TOKEN_S).contains(&(now_s - at))
        {
            return Ok(token.clone());
        }
        let token = self.sign(team, now_s)?;
        *held = Some((now_s, token.clone()));
        Ok(token)
    }

    /// Forgets the token when Apple allows a new one already.
    fn renew(&self, now_s: i64) -> bool {
        let mut held = self.token.lock().unwrap_or_else(PoisonError::into_inner);
        let is_old = held
            .as_ref()
            .is_some_and(|(at, _)| now_s - at >= TOKEN_MIN_S);
        if is_old {
            *held = None;
        }
        is_old
    }

    /// Logs what went wrong, once until something else happens.
    fn note(&self, outcome: &Outcome, environment: Environment) {
        let trouble = match outcome {
            Outcome::Sent | Outcome::Gone(_) => None,
            Outcome::WrongTarget(why) => Some(format!(
                "Apple does not take a device's registration for {} ({why}); no push for that device",
                environment.name()
            )),
            Outcome::KeyRefused(why) => Some(format!(
                "Apple does not take the key for {} ({why}); check the key, the team and this Mac's clock",
                environment.name()
            )),
            Outcome::Later { why, .. } => {
                Some(format!("Apple cannot be reached ({why}); trying again"))
            }
            Outcome::Refused(why) => Some(format!("Apple does not take a push ({why})")),
        };
        let mut last = self.trouble.lock().unwrap_or_else(PoisonError::into_inner);
        if *last == trouble {
            return;
        }
        match &trouble {
            Some(trouble) => eprintln!("cy-hub: push: {trouble}"),
            None => eprintln!("cy-hub: push works again"),
        }
        *last = trouble;
    }
}

/// A key id or a team id.
fn is_apple_id(id: &str) -> bool {
    id.len() == 10
        && id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// One push.
#[derive(Debug)]
pub struct Push<'a> {
    /// The device token in hex, and nothing else: it becomes part of the address.
    pub token: &'a str,
    /// The app's bundle id.
    pub topic: &'a str,
    /// Which service knows the token.
    pub environment: Environment,
    /// Shown at once; else it only wakes the app.
    pub is_alert: bool,
    /// A later push with the same one replaces this one on the device.
    pub collapse_id: &'a str,
    /// Until when Apple may keep it for a device that is away, in seconds; 0: not at all.
    pub expires_s: i64,
    /// The JSON.
    pub payload: &'a Value,
}

/// What became of a push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Apple took it.
    Sent,
    /// The device token is no longer valid, since this time in milliseconds.
    Gone(Option<i64>),
    /// Apple does not take this token for this app and environment, or the key not for this app.
    WrongTarget(&'static str),
    /// Apple does not take the key.
    KeyRefused(&'static str),
    /// Nobody answered, or Apple asks for a pause: worth another try.
    Later {
        /// Apple wants the pause to be long.
        is_slow: bool,
        /// Why, for the log.
        why: &'static str,
    },
    /// Apple does not take the push itself, which is a mistake in here.
    Refused(&'static str),
}

/// Apple's reasons (documentation, "Handling notification responses from APNs"). Only these get
/// into a log: the answer is somebody else's text.
const REASONS: [&str; 31] = [
    "BadCertificate",
    "BadCertificateEnvironment",
    "BadCollapseId",
    "BadDeviceToken",
    "BadEnvironmentKeyIdInToken",
    "BadExpirationDate",
    "BadMessageId",
    "BadPath",
    "BadPriority",
    "BadTopic",
    "DeviceTokenNotForTopic",
    "DuplicateHeaders",
    "ExpiredProviderToken",
    "ExpiredToken",
    "Forbidden",
    "IdleTimeout",
    "InternalServerError",
    "InvalidProviderToken",
    "InvalidPushType",
    "MethodNotAllowed",
    "MissingDeviceToken",
    "MissingProviderToken",
    "MissingTopic",
    "PayloadEmpty",
    "PayloadTooLarge",
    "ServiceUnavailable",
    "Shutdown",
    "TooManyProviderTokenUpdates",
    "TooManyRequests",
    "TopicDisallowed",
    "Unregistered",
];

/// The connection to Apple with the keys.
pub struct Apns {
    http: reqwest::Client,
    team: String,
    sandbox: Option<Key>,
    production: Option<Key>,
    server: Option<String>,
}

impl fmt::Debug for Apns {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Apns")
    }
}

impl Apns {
    /// Reads the keys. `None` when no key can be used: the hub then runs without push, because
    /// requests and decisions do not need it. Says in the log what it does.
    #[must_use]
    pub fn open(config: &Config) -> Option<Self> {
        match Self::try_open(config) {
            Ok(apns) => {
                let on = [Environment::Sandbox, Environment::Production];
                let on: Vec<&str> = on
                    .into_iter()
                    .filter(|e| apns.serves(*e))
                    .map(Environment::name)
                    .collect();
                eprintln!("cy-hub: push is on ({})", on.join(", "));
                Some(apns)
            }
            Err(e) => {
                eprintln!("cy-hub: push is off: {e}");
                None
            }
        }
    }

    fn try_open(config: &Config) -> Result<Self, String> {
        if !is_apple_id(&config.team) {
            return Err("the team is ten capital letters and digits".to_owned());
        }
        if let Some(server) = &config.server
            && !is_loopback(server)
        {
            return Err("a stand-in for Apple is `http://127.0.0.1:<port>`".to_owned());
        }
        let mut problem = "no key was given".to_owned();
        let mut read = |path: &Option<PathBuf>| {
            let path = path.as_deref()?;
            Key::read(path)
                .map_err(|e| {
                    problem = format!("{}: {e}", path.display());
                    eprintln!("cy-hub: push: {problem}");
                })
                .ok()
        };
        let (sandbox, production) = (read(&config.sandbox), read(&config.production));
        if sandbox.is_none() && production.is_none() {
            return Err(problem);
        }
        let http = reqwest::Client::builder()
            .http2_prior_knowledge()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            // A Mac that slept has a dead connection: find that out before the timeout.
            .http2_keep_alive_interval(Duration::from_secs(3))
            .http2_keep_alive_timeout(Duration::from_secs(3))
            .pool_idle_timeout(Duration::from_mins(5))
            .build()
            .map_err(|_| "the HTTP client did not start")?;
        Ok(Self {
            http,
            team: config.team.clone(),
            sandbox,
            production,
            server: config.server.clone(),
        })
    }

    fn key(&self, environment: Environment) -> Option<&Key> {
        match environment {
            Environment::Sandbox => self.sandbox.as_ref(),
            Environment::Production => self.production.as_ref(),
        }
    }

    /// Whether there is a key for `environment`.
    #[must_use]
    pub fn serves(&self, environment: Environment) -> bool {
        self.key(environment).is_some()
    }

    /// Whether there is a key that Apple did not refuse the last time.
    #[must_use]
    pub fn works(&self) -> bool {
        [&self.sandbox, &self.production]
            .into_iter()
            .flatten()
            .any(|key| !key.refused.load(Ordering::Relaxed))
    }

    /// Sends one push, `now` being the time in milliseconds.
    pub async fn send(&self, push: &Push<'_>, now: i64) -> Outcome {
        let Some(key) = self.key(push.environment) else {
            return Outcome::KeyRefused("there is no key for this environment");
        };
        let mut outcome = self.attempt(key, push, now / 1000).await;
        if outcome == Outcome::KeyRefused("ExpiredProviderToken") && key.renew(now / 1000) {
            outcome = self.attempt(key, push, now / 1000).await;
        }
        match &outcome {
            Outcome::KeyRefused(_) => key.refused.store(true, Ordering::Relaxed),
            Outcome::Later { .. } => {}
            _ => key.refused.store(false, Ordering::Relaxed),
        }
        key.note(&outcome, push.environment);
        outcome
    }

    async fn attempt(&self, key: &Key, push: &Push<'_>, now_s: i64) -> Outcome {
        let Ok(token) = key.token(&self.team, now_s) else {
            return Outcome::KeyRefused("the key does not sign");
        };
        let server = self
            .server
            .as_deref()
            .unwrap_or_else(|| push.environment.server());
        let (kind, priority) = if push.is_alert {
            ("alert", "10")
        } else {
            ("background", "5")
        };
        let Ok(mut authorization) = HeaderValue::try_from(format!("bearer {token}")) else {
            return Outcome::KeyRefused("the key does not sign");
        };
        authorization.set_sensitive(true);
        let mut call = self
            .http
            .post(format!("{server}/3/device/{}", push.token))
            .header("authorization", authorization)
            .header("apns-topic", push.topic)
            .header("apns-push-type", kind)
            .header("apns-priority", priority)
            .header("apns-expiration", push.expires_s.to_string())
            .header("content-type", "application/json")
            .body(push.payload.to_string());
        if push.collapse_id.len() <= MAX_COLLAPSE_ID {
            call = call.header("apns-collapse-id", push.collapse_id);
        }
        let answer = match call.send().await {
            Ok(answer) => answer,
            Err(e) => {
                let why = if e.is_timeout() {
                    "no answer in time"
                } else if e.is_connect() {
                    "no connection"
                } else {
                    "the connection broke"
                };
                return Outcome::Later {
                    is_slow: false,
                    why,
                };
            }
        };
        let status = answer.status().as_u16();
        let body: Value = match answer.bytes().await {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
            Err(_) => Value::Null,
        };
        meaning(status, &body)
    }
}

/// `http://127.0.0.1:<port>`, and nothing that only begins like it.
fn is_loopback(server: &str) -> bool {
    server
        .strip_prefix("http://")
        .and_then(|address| address.parse::<std::net::SocketAddr>().ok())
        .is_some_and(|address| address.ip().is_loopback())
}

/// What Apple's answer means for the push, the token and the key.
fn meaning(status: u16, body: &Value) -> Outcome {
    let given = body.get("reason").and_then(Value::as_str);
    let reason = REASONS
        .into_iter()
        .find(|known| Some(*known) == given)
        .unwrap_or("a reason this hub does not know");
    match (status, reason) {
        (200, _) => Outcome::Sent,
        (410, _) => Outcome::Gone(body.get("timestamp").and_then(Value::as_i64)),
        (400, "BadDeviceToken" | "DeviceTokenNotForTopic" | "BadTopic" | "TopicDisallowed") => {
            Outcome::WrongTarget(reason)
        }
        (403, _) => Outcome::KeyRefused(reason),
        // The server goes away; another one is there at once.
        (503, "Shutdown") => Outcome::Later {
            is_slow: false,
            why: reason,
        },
        (429 | 500.., _) => Outcome::Later {
            is_slow: true,
            why: reason,
        },
        _ => Outcome::Refused(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_and_what_they_mean() {
        let of = |status, reason: &str| meaning(status, &json!({ "reason": reason }));
        assert_eq!(meaning(200, &Value::Null), Outcome::Sent);
        assert_eq!(
            meaning(410, &json!({ "reason": "Unregistered", "timestamp": 7 })),
            Outcome::Gone(Some(7))
        );
        assert_eq!(
            of(400, "BadDeviceToken"),
            Outcome::WrongTarget("BadDeviceToken")
        );
        assert_eq!(
            of(403, "InvalidProviderToken"),
            Outcome::KeyRefused("InvalidProviderToken")
        );
        assert_eq!(
            of(413, "PayloadTooLarge"),
            Outcome::Refused("PayloadTooLarge")
        );
        for (status, reason, slow) in [
            (429, "TooManyRequests", true),
            (500, "InternalServerError", true),
            (503, "Shutdown", false),
        ] {
            let Outcome::Later { is_slow, .. } = of(status, reason) else {
                panic!("{reason} is worth another try");
            };
            assert_eq!(is_slow, slow, "{reason}");
        }
        // Somebody else's words never reach the log.
        let Outcome::Refused(why) = of(400, "token abcd is bad") else {
            panic!("refused");
        };
        assert!(!why.contains("abcd"));
    }

    #[tokio::test]
    async fn a_provider_token_is_used_for_fifty_minutes() {
        let dir = tempfile::tempdir().unwrap();
        let apple = crate::dev::apns::StandIn::start(dir.path(), false)
            .await
            .unwrap();
        let key = Key::read(apple.key_file()).unwrap();
        let first = key.token("TEAM", 1000).unwrap();
        assert_eq!(key.token("TEAM", 1000 + TOKEN_S - 1).unwrap(), first);
        assert_ne!(key.token("TEAM", 1000 + TOKEN_S).unwrap(), first);
        // Apple says that it expired: a new one, but not more often than Apple allows.
        assert!(!key.renew(1000 + TOKEN_S + TOKEN_MIN_S - 1));
        assert!(key.renew(1000 + TOKEN_S + TOKEN_MIN_S));
        // A clock that was set back.
        assert!(key.token("TEAM", 1000 + TOKEN_S).is_ok());
        assert_ne!(key.token("TEAM", 10).unwrap(), first);
    }

    #[test]
    fn only_a_stand_in_on_this_machine() {
        assert!(is_loopback("http://127.0.0.1:4000"));
        for other in [
            "https://api.push.apple.com",
            "http://127.0.0.1.example.com:80",
            "http://127.0.0.1:80@example.com",
            "http://10.0.0.1:80",
            "http://127.0.0.1:80/x",
        ] {
            assert!(!is_loopback(other), "{other}");
        }
    }
}
