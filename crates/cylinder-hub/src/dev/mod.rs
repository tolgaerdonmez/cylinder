//! Development tools: a box and a device with software keys and a stand-in for Apple's push
//! service, to try and test the hub and the apps without cylinder. Their folders hold private keys in clear: use throwaway folders.

pub mod apns;
pub mod box_;
pub mod device;
mod scenarios;
mod world;

use std::fs::{File, OpenOptions};
use std::io::{Read as _, Seek as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Result of a development command.
pub type DevResult<T> = Result<T, String>;

pub(crate) fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Prints a line; ends the program when nobody reads any more (`… | head`).
pub(crate) fn say(line: &str) {
    if writeln!(std::io::stdout().lock(), "{line}").is_err() {
        std::process::exit(0);
    }
}

pub(crate) fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

pub(crate) fn hex(bytes: usize) -> DevResult<String> {
    crate::random_hex(bytes).map_err(|e| e.message)
}

pub(crate) fn seed() -> DevResult<[u8; 32]> {
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(text)?;
    Ok(seed)
}

/// A JSON file that several commands may change at the same time.
#[derive(Debug)]
pub(crate) struct Saved {
    path: PathBuf,
}

impl Saved {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn open(&self, create: bool) -> DevResult<File> {
        if create && let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(text)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(create)
            .truncate(false)
            .mode(0o600)
            .open(&self.path)
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        file.lock().map_err(text)?;
        Ok(file)
    }

    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    pub fn load<T: DeserializeOwned>(&self) -> DevResult<T> {
        let mut data = String::new();
        self.open(false)?.read_to_string(&mut data).map_err(text)?;
        serde_json::from_str(&data).map_err(|e| format!("{}: {e}", self.path.display()))
    }

    pub fn create<T: Serialize>(&self, value: &T) -> DevResult<()> {
        let mut file = self.open(true)?;
        write(&mut file, value)
    }

    /// Changes the file; the lock is held during `f`, so `f` must not wait for the network.
    pub fn update<T: DeserializeOwned + Serialize, R>(
        &self,
        f: impl FnOnce(&mut T) -> DevResult<R>,
    ) -> DevResult<R> {
        let mut file = self.open(false)?;
        let mut data = String::new();
        file.read_to_string(&mut data).map_err(text)?;
        let mut value: T = serde_json::from_str(&data).map_err(text)?;
        let out = f(&mut value)?;
        write(&mut file, &value)?;
        Ok(out)
    }
}

fn write<T: Serialize>(file: &mut File, value: &T) -> DevResult<()> {
    let data = serde_json::to_vec_pretty(value).map_err(text)?;
    file.rewind().map_err(text)?;
    file.set_len(0).map_err(text)?;
    file.write_all(&data).map_err(text)
}

/// The hub's API at any of its three kinds of address.
#[derive(Debug, Clone)]
pub struct Api {
    client: reqwest::Client,
    base: String,
}

/// An answer: the status and the JSON body (`null` when empty).
#[derive(Debug, Clone)]
pub struct Answer {
    /// The HTTP status.
    pub status: u16,
    /// The body.
    pub body: Value,
    /// The body as it arrived.
    pub text: String,
}

impl Answer {
    /// The body of a success.
    ///
    /// # Errors
    ///
    /// `code: message` of an error answer.
    pub fn ok(self) -> DevResult<Value> {
        if (200..300).contains(&self.status) {
            return Ok(self.body);
        }
        Err(self.error())
    }

    /// The text of a success, for bodies whose exact bytes matter.
    ///
    /// # Errors
    ///
    /// As [`Answer::ok`].
    pub fn ok_text(self) -> DevResult<String> {
        if (200..300).contains(&self.status) {
            return Ok(self.text);
        }
        Err(self.error())
    }

    fn error(&self) -> String {
        let of = |key: &str| {
            self.body
                .pointer(&format!("/error/{key}"))
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_owned()
        };
        format!("{} {}: {}", self.status, of("code"), of("message"))
    }
}

impl Api {
    /// A client for `https://…`, `http://127.0.0.1:<port>` or `unix:<path>`.
    ///
    /// # Errors
    ///
    /// Another kind of address.
    pub fn new(address: &str) -> DevResult<Self> {
        let builder = reqwest::Client::builder().connect_timeout(Duration::from_secs(5));
        let (builder, base) = if let Some(path) = address.strip_prefix("unix:") {
            let path = Path::new(path).to_owned();
            (builder.unix_socket(path), "http://localhost".to_owned())
        } else if address.starts_with("http://") || address.starts_with("https://") {
            (builder, address.trim_end_matches('/').to_owned())
        } else {
            return Err(format!("`{address}` is not an https, http or unix address"));
        };
        Ok(Self {
            client: builder.build().map_err(text)?,
            base,
        })
    }

    /// Sends one call and returns the open response.
    ///
    /// # Errors
    ///
    /// The hub cannot be reached.
    pub async fn open(
        &self,
        method: &str,
        target: &str,
        headers: &[(&'static str, String)],
        body: Vec<u8>,
    ) -> DevResult<reqwest::Response> {
        let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(text)?;
        let mut request = self
            .client
            .request(method, format!("{}{target}", self.base));
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        if !body.is_empty() {
            request = request
                .header("content-type", "application/json")
                .body(body);
        }
        request
            .send()
            .await
            .map_err(|e| format!("the hub at {}: {e}", self.base))
    }

    /// Sends one call and reads the answer.
    ///
    /// # Errors
    ///
    /// The hub cannot be reached or answers with something else than JSON.
    pub async fn call(
        &self,
        method: &str,
        target: &str,
        headers: &[(&'static str, String)],
        body: Vec<u8>,
    ) -> DevResult<Answer> {
        let response = self.open(method, target, headers, body).await?;
        let status = response.status().as_u16();
        let text = response.text().await.map_err(|e| e.to_string())?;
        let body = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).map_err(|e| format!("{status}, not JSON: {e}"))?
        };
        Ok(Answer { status, body, text })
    }
}
