//! Where plugins come from: a local directory, GitHub, an archive URL, npm, `PyPI` or an index.
//!
//! Every source is fetched into a staging directory and ends as a plain plugin directory, so the
//! trust model (manifest, tree hash, signature, store, pin) applies to all of them unchanged.
//! Fetching runs nothing from the plugin: archives and packages are only unpacked (see
//! [`archive`](super::archive)), npm lifecycle scripts never run, `PyPI` installs only pure-Python
//! wheels, and repositories are cloned with hooks off.
//!
//! The hosts default to the public services and can point at mirrors in the owner config:
//!
//! ```toml
//! [sources]
//! github = "https://github.com"           # git clone base: <github>/<owner>/<repo>.git
//! github_api = "https://api.github.com"   # release lookups
//! npm = "https://registry.npmjs.org"
//! pypi = "https://pypi.org"
//! ```

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use base64::Engine as _;
use reqwest::Url;
use serde_json::Value;
use sha2::{Digest, Sha256, Sha512};

use super::archive::{self, Format};
use cylinder_plugin_sdk::manifest::{MANIFEST_FILE, is_plugin_name};

/// Why a source could not be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct SourceError(pub String);

fn fail(message: impl Into<String>) -> SourceError {
    SourceError(message.into())
}

/// The hosts sources are fetched from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hosts {
    /// The git clone base for `github:` repositories.
    pub github: String,
    /// The GitHub API base, for releases.
    pub github_api: String,
    /// The npm registry.
    pub npm: String,
    /// The `PyPI` base (its JSON API lives under `/pypi/`).
    pub pypi: String,
}

impl Default for Hosts {
    fn default() -> Self {
        Self {
            github: "https://github.com".to_owned(),
            github_api: "https://api.github.com".to_owned(),
            npm: "https://registry.npmjs.org".to_owned(),
            pypi: "https://pypi.org".to_owned(),
        }
    }
}

impl Hosts {
    /// The hosts with the owner config's `[sources]` table applied.
    ///
    /// # Errors
    ///
    /// An unknown key, a value that is not a string, or a URL the fetch rules refuse.
    pub fn from_table(table: Option<&toml::Table>) -> Result<Self, SourceError> {
        let mut hosts = Self::default();
        for (key, value) in table.into_iter().flatten() {
            let value = value
                .as_str()
                .ok_or_else(|| fail(format!("[sources] {key} must be a string")))?
                .trim_end_matches('/')
                .to_owned();
            let git = key == "github";
            check_url(&value, git).map_err(|e| fail(format!("[sources] {key}: {e}")))?;
            match key.as_str() {
                "github" => hosts.github = value,
                "github_api" => hosts.github_api = value,
                "npm" => hosts.npm = value,
                "pypi" => hosts.pypi = value,
                _ => {
                    return Err(fail(format!(
                        "[sources] has no key `{key}` (github, github_api, npm, pypi)"
                    )));
                }
            }
        }
        Ok(hosts)
    }
}

/// Checks a URL against the fetch rules: `https`, `http` only to a loopback host, `file` only
/// for git (`git`), and never credentials. Errors name the scheme and host only.
///
/// # Errors
///
/// The URL breaks a rule or does not parse.
pub fn check_url(url: &str, git: bool) -> Result<Url, SourceError> {
    let parsed = Url::parse(url).map_err(|_| fail("not a valid URL"))?;
    let place = format!(
        "{}://{}",
        parsed.scheme(),
        parsed.host_str().unwrap_or_default()
    );
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(fail(format!(
            "URLs carrying credentials are refused ({place}); keep credentials out of sources"
        )));
    }
    let loopback = matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    match parsed.scheme() {
        "https" => Ok(parsed),
        "http" if loopback => Ok(parsed),
        "file" if git => Ok(parsed),
        "http" => Err(fail(format!(
            "plain http is refused except for a loopback host ({place}); use https"
        ))),
        other => Err(fail(format!("the `{other}` scheme is not supported"))),
    }
}

/// A parsed source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A local directory.
    Path(PathBuf),
    /// `github:owner/repo[/subdir][@tag]`.
    GitHub {
        /// The owner.
        owner: String,
        /// The repository.
        repo: String,
        /// The plugin's directory inside the repository.
        subdir: Option<String>,
        /// The tag (a release, or any ref for the tree).
        tag: Option<String>,
    },
    /// An `https://` archive.
    Url(String),
    /// `npm:<package>[@version]`.
    Npm {
        /// The package (`name` or `@scope/name`).
        name: String,
        /// The version (`dist-tags.latest` when absent).
        version: Option<String>,
    },
    /// `pypi:<package>[==version]`.
    PyPi {
        /// The project.
        name: String,
        /// The version (the latest when absent).
        version: Option<String>,
    },
    /// `[<index>/]<name>[@version]`, resolved through the owner's indexes.
    Index {
        /// The index, when qualified.
        index: Option<String>,
        /// The plugin name.
        name: String,
        /// The version (the newest when absent).
        version: Option<String>,
    },
}

fn chars_ok(s: &str, extra: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

fn version_ok(s: &str) -> bool {
    chars_ok(s, ".+_-")
}

fn split_version<'a>(s: &'a str, sep: &str) -> (&'a str, Option<&'a str>) {
    match s.rsplit_once(sep) {
        Some((name, version)) if !name.is_empty() => (name, Some(version)),
        _ => (s, None),
    }
}

impl Source {
    /// Parses a source as `cy plugin add` takes it. A string without one of the prefixes is a
    /// directory when one exists there, else an index name.
    ///
    /// # Errors
    ///
    /// A malformed or refused source.
    pub fn parse(s: &str) -> Result<Self, SourceError> {
        let s = s.trim();
        if let Some(rest) = s.strip_prefix("github:") {
            return Self::github(rest);
        }
        if s.starts_with("https://") || s.starts_with("http://") {
            check_url(s, false)?;
            if Format::of(s).is_none() {
                return Err(fail(
                    "an archive URL must end in .tar.gz, .tgz or .zip".to_owned(),
                ));
            }
            return Ok(Self::Url(s.to_owned()));
        }
        if let Some(rest) = s.strip_prefix("npm:") {
            let (name, version) = if let Some(scoped) = rest.strip_prefix('@') {
                let (n, v) = split_version(scoped, "@");
                (format!("@{n}"), v)
            } else {
                let (n, v) = split_version(rest, "@");
                (n.to_owned(), v)
            };
            let bare = name.strip_prefix('@').unwrap_or(&name);
            let scoped_ok = match bare.split_once('/') {
                Some((scope, pkg)) => {
                    name.starts_with('@') && chars_ok(scope, "._~-") && chars_ok(pkg, "._~-")
                }
                None => !name.starts_with('@') && chars_ok(bare, "._~-"),
            };
            if !scoped_ok || version.is_some_and(|v| !version_ok(v)) {
                return Err(fail(format!(
                    "`npm:{rest}` is not `npm:<package>[@version]`"
                )));
            }
            return Ok(Self::Npm {
                name,
                version: version.map(str::to_owned),
            });
        }
        if let Some(rest) = s.strip_prefix("pypi:") {
            let (name, version) = split_version(rest, "==");
            if !chars_ok(name, "._-") || version.is_some_and(|v| !version_ok(v)) {
                return Err(fail(format!(
                    "`pypi:{rest}` is not `pypi:<package>[==version]`"
                )));
            }
            return Ok(Self::PyPi {
                name: name.to_owned(),
                version: version.map(str::to_owned),
            });
        }
        let path = Path::new(s);
        if path.is_dir() {
            return Ok(Self::Path(
                std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()),
            ));
        }
        let (qualified, version) = split_version(s, "@");
        let (index, name) = match qualified.split_once('/') {
            Some((index, name)) => (Some(index), name),
            None => (None, qualified),
        };
        if is_plugin_name(name)
            && index.is_none_or(is_plugin_name)
            && version.is_none_or(version_ok)
        {
            return Ok(Self::Index {
                index: index.map(str::to_owned),
                name: name.to_owned(),
                version: version.map(str::to_owned),
            });
        }
        if s.contains('/') || s.starts_with('.') {
            return Err(fail(format!("`{s}` is not a directory")));
        }
        Err(fail(format!(
            "`{s}` is not a source (a directory, github:owner/repo[@tag], an https archive, \
             npm:<package>, pypi:<package> or an index name)"
        )))
    }

    fn github(rest: &str) -> Result<Self, SourceError> {
        let bad = || {
            fail(format!(
                "`github:{rest}` is not `github:owner/repo[/subdir][@tag]`"
            ))
        };
        let (path, tag) = split_version(rest, "@");
        let part_ok = |p: &&str| chars_ok(p, "._-") && *p != "." && *p != "..";
        let mut parts = path.split('/');
        let owner = parts.next().filter(part_ok).ok_or_else(bad)?;
        let repo = parts.next().filter(part_ok).ok_or_else(bad)?;
        let sub: Vec<&str> = parts.collect();
        if !sub.iter().all(part_ok) {
            return Err(bad());
        }
        if tag.is_some_and(|t| !chars_ok(t, "._/+-")) {
            return Err(bad());
        }
        Ok(Self::GitHub {
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            subdir: (!sub.is_empty()).then(|| sub.join("/")),
            tag: tag.map(str::to_owned),
        })
    }

    /// The plugin directory inside the fetched tree, when the source names one.
    #[must_use]
    pub fn subdir(&self) -> Option<&str> {
        match self {
            Self::GitHub { subdir, .. } => subdir.as_deref(),
            _ => None,
        }
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Path(p) => write!(f, "{}", p.display()),
            Self::GitHub {
                owner,
                repo,
                subdir,
                tag,
            } => {
                write!(f, "github:{owner}/{repo}")?;
                if let Some(s) = subdir {
                    write!(f, "/{s}")?;
                }
                if let Some(t) = tag {
                    write!(f, "@{t}")?;
                }
                Ok(())
            }
            Self::Url(u) => f.write_str(u),
            Self::Npm { name, version } => {
                write!(f, "npm:{name}")?;
                version.iter().try_for_each(|v| write!(f, "@{v}"))
            }
            Self::PyPi { name, version } => {
                write!(f, "pypi:{name}")?;
                version.iter().try_for_each(|v| write!(f, "=={v}"))
            }
            Self::Index {
                index,
                name,
                version,
            } => {
                if let Some(i) = index {
                    write!(f, "{i}/")?;
                }
                f.write_str(name)?;
                version.iter().try_for_each(|v| write!(f, "@{v}"))
            }
        }
    }
}

/// A fetched tree in a staging directory (removed on drop).
#[derive(Debug)]
pub struct Staged {
    dir: Option<tempfile::TempDir>,
    /// The reproducible form of what was fetched (`git+<url>#<commit>` or a download URL), or
    /// `None` when the source itself is reproducible (a directory or an archive URL).
    pub resolved: Option<String>,
    /// For a local directory: the directory itself (nothing is staged).
    local: Option<PathBuf>,
}

impl Staged {
    /// The top of the fetched tree.
    #[must_use]
    pub fn top(&self) -> &Path {
        match (&self.local, &self.dir) {
            (Some(local), _) => local,
            (None, Some(dir)) => dir.path(),
            (None, None) => Path::new("."),
        }
    }
}

/// What fetching needs: hosts and an HTTP client.
#[derive(Debug, Clone)]
pub struct Fetcher {
    /// The hosts.
    pub hosts: Hosts,
    client: reqwest::Client,
}

fn staging() -> Result<tempfile::TempDir, SourceError> {
    tempfile::Builder::new()
        .prefix("cylinder-fetch-")
        .tempdir()
        .map_err(|e| fail(format!("cannot create a staging directory: {e}")))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The OS and architecture words a release asset name must carry for this machine.
fn platform_tokens() -> (&'static [&'static str], &'static [&'static str]) {
    let os: &[&str] = match std::env::consts::OS {
        "macos" => &["macos", "darwin", "apple"],
        "linux" => &["linux"],
        _ => &[],
    };
    let arch: &[&str] = match std::env::consts::ARCH {
        "aarch64" => &["aarch64", "arm64"],
        "x86_64" => &["x86_64", "amd64"],
        _ => &[],
    };
    (os, arch)
}

/// Whether a release asset's name fits this machine and is an archive.
#[must_use]
pub fn asset_matches(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let (os, arch) = platform_tokens();
    os.iter().any(|t| lower.contains(t))
        && arch.iter().any(|t| lower.contains(t))
        && Format::of(&lower).is_some()
}

impl Fetcher {
    /// A fetcher for `hosts`.
    ///
    /// # Errors
    ///
    /// The HTTP client cannot be built.
    pub fn new(hosts: Hosts) -> Result<Self, SourceError> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("cylinder/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                // Release assets redirect to a download host; never to plain http elsewhere.
                if attempt.previous().len() > 5 {
                    attempt.error("too many redirects")
                } else if check_url(attempt.url().as_str(), false).is_err() {
                    attempt.error("redirect to a refused URL")
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .map_err(|e| fail(format!("cannot build the HTTP client: {e}")))?;
        Ok(Self { hosts, client })
    }

    async fn response(&self, url: &str) -> Result<reqwest::Response, SourceError> {
        let parsed = check_url(url, false)?;
        let place = format!(
            "{}://{}{}",
            parsed.scheme(),
            parsed.host_str().unwrap_or_default(),
            parsed.path()
        );
        self.client
            .get(parsed)
            .send()
            .await
            .map_err(|e| fail(format!("fetching {place} failed: {}", e.without_url())))
    }

    async fn body(&self, url: &str) -> Result<(u16, Vec<u8>), SourceError> {
        let mut response = self.response(url).await?;
        let status = response.status().as_u16();
        if response
            .content_length()
            .is_some_and(|n| n > archive::MAX_SIZE)
        {
            return Err(fail(format!(
                "{url} is larger than {} MiB",
                archive::MAX_SIZE / 1024 / 1024
            )));
        }
        let mut out = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| fail(format!("reading {url} failed: {}", e.without_url())))?
        {
            out.extend_from_slice(&chunk);
            if out.len() as u64 > archive::MAX_SIZE {
                return Err(fail(format!(
                    "{url} is larger than {} MiB",
                    archive::MAX_SIZE / 1024 / 1024
                )));
            }
        }
        Ok((status, out))
    }

    async fn get(&self, url: &str) -> Result<Vec<u8>, SourceError> {
        match self.body(url).await? {
            (200..=299, bytes) => Ok(bytes),
            (status, _) => Err(fail(format!("{url} answered HTTP {status}"))),
        }
    }

    async fn json(&self, url: &str) -> Result<Option<Value>, SourceError> {
        match self.body(url).await? {
            (404, _) => Ok(None),
            (200..=299, bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| fail(format!("{url} did not answer JSON: {e}"))),
            (status, _) => Err(fail(format!("{url} answered HTTP {status}"))),
        }
    }

    /// Fetches `source` (not an index name) into a staging directory.
    ///
    /// # Errors
    ///
    /// The fetch failed or a rule refused it.
    pub async fn fetch(&self, source: &Source) -> Result<Staged, SourceError> {
        match source {
            Source::Path(path) => {
                if !path.is_dir() {
                    return Err(fail(format!("{} is not a directory", path.display())));
                }
                Ok(Staged {
                    dir: None,
                    resolved: None,
                    local: Some(path.clone()),
                })
            }
            Source::Url(url) => {
                let staged = self.archive(url).await?;
                Ok(Staged {
                    resolved: None,
                    ..staged
                })
            }
            Source::GitHub {
                owner, repo, tag, ..
            } => {
                if let Some(asset) = self.release_asset(owner, repo, tag.as_deref()).await? {
                    return self.archive(&asset).await;
                }
                let url = format!("{}/{owner}/{repo}.git", self.hosts.github);
                clone(&url, tag.as_deref(), None).await
            }
            Source::Npm { name, version } => self.npm(name, version.as_deref()).await,
            Source::PyPi { name, version } => self.pypi(name, version.as_deref()).await,
            Source::Index { name, .. } => Err(fail(format!(
                "`{name}` is an index name; resolve it through an index first"
            ))),
        }
    }

    /// Fetches a pin's `resolved` form (`git+<url>#<commit>` or a download URL); `source` gives
    /// the tag a repository pin was installed from.
    ///
    /// # Errors
    ///
    /// The fetch failed, or a tag now points elsewhere.
    pub async fn fetch_resolved(
        &self,
        resolved: &str,
        source: &Source,
    ) -> Result<Staged, SourceError> {
        if let Some(rest) = resolved.strip_prefix("git+") {
            let (url, commit) = rest
                .rsplit_once('#')
                .ok_or_else(|| fail(format!("`{resolved}` has no commit")))?;
            check_url(url, true)?;
            let tag = match source {
                Source::GitHub { tag, .. } => tag.as_deref(),
                _ => None,
            };
            return clone(url, tag, Some(commit)).await;
        }
        self.archive(resolved).await
    }

    async fn archive(&self, url: &str) -> Result<Staged, SourceError> {
        let format = Format::of(url)
            .ok_or_else(|| fail(format!("{url} is not a .tar.gz, .tgz or .zip archive")))?;
        let bytes = self.get(url).await?;
        let dir = staging()?;
        archive::unpack(format, &bytes, dir.path(), 0).map_err(|e| fail(e.to_string()))?;
        Ok(Staged {
            dir: Some(dir),
            resolved: Some(url.to_owned()),
            local: None,
        })
    }

    async fn release_asset(
        &self,
        owner: &str,
        repo: &str,
        tag: Option<&str>,
    ) -> Result<Option<String>, SourceError> {
        let api = &self.hosts.github_api;
        let url = match tag {
            Some(tag) => format!("{api}/repos/{owner}/{repo}/releases/tags/{tag}"),
            None => format!("{api}/repos/{owner}/{repo}/releases/latest"),
        };
        let release = self.json(&url).await.map_err(|e| {
            if e.0.ends_with("HTTP 403") || e.0.ends_with("HTTP 429") {
                fail(format!(
                    "{} (GitHub allows 60 unauthenticated API requests per hour)",
                    e.0
                ))
            } else {
                e
            }
        })?;
        let Some(release) = release else {
            return Ok(None);
        };
        let assets = release["assets"].as_array().cloned().unwrap_or_default();
        Ok(assets.iter().find_map(|a| {
            let name = a["name"].as_str()?;
            asset_matches(name)
                .then(|| a["browser_download_url"].as_str().map(str::to_owned))
                .flatten()
        }))
    }

    async fn npm(&self, name: &str, version: Option<&str>) -> Result<Staged, SourceError> {
        let url = format!("{}/{}", self.hosts.npm, name.replace('/', "%2F"));
        let doc = self
            .json(&url)
            .await?
            .ok_or_else(|| fail(format!("npm package `{name}` does not exist")))?;
        let version = match version {
            Some(v) => v.to_owned(),
            None => doc["dist-tags"]["latest"]
                .as_str()
                .ok_or_else(|| fail(format!("npm package `{name}` has no latest version")))?
                .to_owned(),
        };
        let meta = &doc["versions"][&version];
        if meta.is_null() {
            return Err(fail(format!(
                "npm package `{name}` has no version {version}"
            )));
        }
        let bundled: BTreeSet<String> = match (
            meta.get("bundleDependencies")
                .or_else(|| meta.get("bundledDependencies")),
            meta["dependencies"].as_object(),
        ) {
            (Some(Value::Bool(true)), Some(deps)) => deps.keys().cloned().collect(),
            (Some(Value::Array(list)), _) => list
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
            _ => BTreeSet::new(),
        };
        let missing: Vec<&String> = meta["dependencies"]
            .as_object()
            .map(|deps| deps.keys().filter(|d| !bundled.contains(*d)).collect())
            .unwrap_or_default();
        if !missing.is_empty() {
            return Err(fail(format!(
                "npm package `{name}` {version} depends on {} without bundling them; plugins \
                 must ship their dependencies (installs resolve nothing and run no scripts)",
                missing
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let tarball = meta["dist"]["tarball"]
            .as_str()
            .ok_or_else(|| fail(format!("npm package `{name}` {version} has no tarball")))?;
        let integrity = meta["dist"]["integrity"]
            .as_str()
            .and_then(|i| i.split_whitespace().find_map(|p| p.strip_prefix("sha512-")))
            .ok_or_else(|| {
                fail(format!(
                    "npm package `{name}` {version} publishes no sha512 integrity"
                ))
            })?;
        let expected = base64::engine::general_purpose::STANDARD
            .decode(integrity)
            .map_err(|_| fail(format!("npm package `{name}` has a malformed integrity")))?;
        let bytes = self.get(tarball).await?;
        if Sha512::digest(&bytes).as_slice() != expected.as_slice() {
            return Err(fail(format!(
                "npm package `{name}` {version}: the tarball does not match the registry's \
                 integrity"
            )));
        }
        let dir = staging()?;
        archive::unpack(Format::TarGz, &bytes, dir.path(), 0).map_err(|e| fail(e.to_string()))?;
        Ok(Staged {
            dir: Some(dir),
            resolved: Some(tarball.to_owned()),
            local: None,
        })
    }

    async fn pypi(&self, name: &str, version: Option<&str>) -> Result<Staged, SourceError> {
        let base = &self.hosts.pypi;
        let url = match version {
            Some(v) => format!("{base}/pypi/{name}/{v}/json"),
            None => format!("{base}/pypi/{name}/json"),
        };
        let doc = self.json(&url).await?.ok_or_else(|| {
            fail(format!(
                "PyPI project `{name}`{} does not exist",
                version.map(|v| format!(" {v}")).unwrap_or_default()
            ))
        })?;
        let found = doc["info"]["version"].as_str().unwrap_or("?").to_owned();
        let requires: Vec<&str> = doc["info"]["requires_dist"]
            .as_array()
            .map(|r| {
                r.iter()
                    .filter_map(Value::as_str)
                    .filter(|r| !r.replace(' ', "").contains("extra=="))
                    .collect()
            })
            .unwrap_or_default();
        if !requires.is_empty() {
            return Err(fail(format!(
                "PyPI project `{name}` {found} requires {}; plugins must ship their \
                 dependencies (installs resolve nothing and build nothing)",
                requires.join(", ")
            )));
        }
        let urls = doc["urls"].as_array().cloned().unwrap_or_default();
        let wheel = urls.iter().find(|u| {
            u["packagetype"] == "bdist_wheel"
                && u["filename"].as_str().is_some_and(|f| {
                    f.ends_with("-py3-none-any.whl") || f.ends_with("-py2.py3-none-any.whl")
                })
        });
        let Some(wheel) = wheel else {
            return Err(fail(format!(
                "PyPI project `{name}` {found} has no pure-Python wheel; only wheels are \
                 installed (building an sdist runs its code)"
            )));
        };
        let file_url = wheel["url"]
            .as_str()
            .ok_or_else(|| fail(format!("PyPI project `{name}`: the wheel has no URL")))?;
        let digest = wheel["digests"]["sha256"]
            .as_str()
            .ok_or_else(|| fail(format!("PyPI project `{name}`: the wheel has no sha256")))?;
        let bytes = self.get(file_url).await?;
        if hex(&Sha256::digest(&bytes)) != digest.to_ascii_lowercase() {
            return Err(fail(format!(
                "PyPI project `{name}` {found}: the wheel does not match the published sha256"
            )));
        }
        let dir = staging()?;
        archive::unpack(Format::Zip, &bytes, dir.path(), 0).map_err(|e| fail(e.to_string()))?;
        Ok(Staged {
            dir: Some(dir),
            resolved: Some(file_url.to_owned()),
            local: None,
        })
    }
}

async fn git(args: &[&str], dir: Option<&Path>) -> Result<String, SourceError> {
    let mut cmd = tokio::process::Command::new("git");
    if let Some(dir) = dir {
        cmd.arg("-C").arg(dir);
    }
    let out = cmd
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "advice.detachedHead=false",
        ])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| fail(format!("cannot run git: {e}")))?;
    if !out.status.success() {
        return Err(fail(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Clones `url` at `tag` (the default branch without one) or, with `commit` and no tag, fetches
/// that commit; drops `.git` and records `git+<url>#<commit>`.
async fn clone(url: &str, tag: Option<&str>, commit: Option<&str>) -> Result<Staged, SourceError> {
    check_url(url, true)?;
    let dir = staging()?;
    let tree = dir.path().join(".cylinder-clone");
    let tree_arg = tree.to_string_lossy().into_owned();
    if let (None, Some(commit)) = (tag, commit) {
        git(&["init", "-q", &tree_arg], None).await?;
        git(&["fetch", "-q", "--depth", "1", url, commit], Some(&tree)).await?;
        git(&["checkout", "-q", "FETCH_HEAD"], Some(&tree)).await?;
    } else {
        let mut args = vec!["clone", "-q", "--depth", "1", "--no-recurse-submodules"];
        if let Some(tag) = tag {
            args.extend(["--branch", tag]);
        }
        args.extend(["--", url, &tree_arg]);
        git(&args, None).await?;
    }
    let head = git(&["rev-parse", "HEAD"], Some(&tree)).await?;
    if let Some(commit) = commit
        && head != commit
    {
        return Err(fail(format!(
            "`{}` now points to {head}, but the pin was approved at {commit}",
            tag.unwrap_or("the ref")
        )));
    }
    std::fs::remove_dir_all(tree.join(".git")).map_err(|e| fail(e.to_string()))?;
    // Move the tree up so the staging directory's top is the repository root.
    let top = dir.path();
    for entry in std::fs::read_dir(&tree).map_err(|e| fail(e.to_string()))? {
        let entry = entry.map_err(|e| fail(e.to_string()))?;
        std::fs::rename(entry.path(), top.join(entry.file_name()))
            .map_err(|e| fail(e.to_string()))?;
    }
    std::fs::remove_dir(&tree).map_err(|e| fail(e.to_string()))?;
    Ok(Staged {
        dir: Some(dir),
        resolved: Some(format!("git+{url}#{head}")),
        local: None,
    })
}

/// The directory holding `file` inside a fetched tree: the top, else `subdir`, else the one
/// top-level directory that holds it (looking one level deeper through a lone wrapper
/// directory, as in `package/` or `name-1.0/`).
///
/// # Errors
///
/// No candidate, or several without a `subdir`.
pub fn find_root(top: &Path, subdir: Option<&str>, file: &str) -> Result<PathBuf, SourceError> {
    if let Some(sub) = subdir {
        let dir = top.join(sub);
        if dir.join(file).is_file() {
            return Ok(dir);
        }
        // A release archive may wrap the repository in one directory.
        if let Some(only) = lone_dir(top)
            && only.join(sub).join(file).is_file()
        {
            return Ok(only.join(sub));
        }
        return Err(fail(format!("`{sub}` holds no {file}")));
    }
    let mut dir = top.to_path_buf();
    for _ in 0..2 {
        if dir.join(file).is_file() {
            return Ok(dir);
        }
        let mut found: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map_err(|e| fail(e.to_string()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.join(file).is_file())
            .collect();
        found.sort();
        match found.len() {
            1 => return Ok(found.remove(0)),
            0 => match lone_dir(&dir) {
                Some(only) => dir = only,
                None => break,
            },
            _ => {
                return Err(fail(format!(
                    "several plugins in one source ({}); name one with github:owner/repo/<dir>",
                    found
                        .iter()
                        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }
    }
    Err(fail(format!("the source holds no {file}")))
}

fn lone_dir(dir: &Path) -> Option<PathBuf> {
    let entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    match entries.as_slice() {
        [only] if only.is_dir() => Some(only.clone()),
        _ => None,
    }
}

/// The plugin directory inside a fetched tree.
///
/// # Errors
///
/// See [`find_root`].
pub fn plugin_root(staged: &Staged, source: &Source) -> Result<PathBuf, SourceError> {
    find_root(staged.top(), source.subdir(), MANIFEST_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Source {
        Source::parse(s).unwrap()
    }

    #[test]
    fn every_prefix_parses_and_prints_back() {
        for s in [
            "github:acme/tools",
            "github:acme/tools@v1.2.0",
            "github:acme/tools/plugins/deploy@v1",
            "https://example.com/p-1.0.tar.gz",
            "http://127.0.0.1:8080/p.zip",
            "npm:cylinder-hello",
            "npm:@acme/hello@1.0.0",
            "pypi:cylinder_hello",
            "pypi:cylinder-hello==1.0",
            "hello",
            "hello@1.2.0",
            "acme/hello@1.2.0",
        ] {
            assert_eq!(parse(s).to_string(), s, "{s}");
        }
        assert_eq!(
            parse("github:acme/tools/plugins/deploy@v1"),
            Source::GitHub {
                owner: "acme".into(),
                repo: "tools".into(),
                subdir: Some("plugins/deploy".into()),
                tag: Some("v1".into()),
            }
        );
        assert_eq!(
            parse("npm:@acme/hello@1.0.0"),
            Source::Npm {
                name: "@acme/hello".into(),
                version: Some("1.0.0".into()),
            }
        );
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(
            parse(tmp.path().to_str().unwrap()),
            Source::Path(_)
        ));
    }

    #[test]
    fn refused_sources() {
        let err = |s: &str| Source::parse(s).unwrap_err().0;
        let secret = "s3cretTOKEN";
        let e = err(&format!("https://user:{secret}@example.com/p.tgz"));
        assert!(e.contains("credentials") && !e.contains(secret), "{e}");
        assert!(err("http://example.com/p.tgz").contains("plain http"));
        assert!(err("https://example.com/p.tar.xz").contains(".tar.gz"));
        assert!(err("github:acme/../x").contains("github:"));
        assert!(err("github:acme").contains("github:"));
        assert!(err("npm:@bad").contains("npm:"));
        assert!(err("./missing/dir").contains("not a directory"));
        assert!(err("Bad Name").contains("not a source"));
        assert!(check_url("file:///tmp/x", true).is_ok());
        assert!(check_url("file:///tmp/x", false).is_err());
    }

    #[test]
    fn hosts_come_from_the_owner_table() {
        let table: toml::Table =
            toml::from_str("npm = \"http://127.0.0.1:9/\"\ngithub = \"file:///m\"").unwrap();
        let hosts = Hosts::from_table(Some(&table)).unwrap();
        assert_eq!(hosts.npm, "http://127.0.0.1:9");
        assert_eq!(hosts.github, "file:///m");
        assert_eq!(hosts.pypi, Hosts::default().pypi);
        let bad: toml::Table = toml::from_str("npm = \"http://evil.example\"").unwrap();
        assert!(Hosts::from_table(Some(&bad)).is_err());
        let unknown: toml::Table = toml::from_str("cargo = \"https://x\"").unwrap();
        assert!(Hosts::from_table(Some(&unknown)).is_err());
    }

    #[test]
    fn roots_are_found_through_wrappers_and_subdirs() {
        let tmp = tempfile::tempdir().unwrap();
        let top = tmp.path();
        std::fs::create_dir_all(top.join("package")).unwrap();
        std::fs::write(top.join("package").join(MANIFEST_FILE), "").unwrap();
        assert_eq!(
            find_root(top, None, MANIFEST_FILE).unwrap(),
            top.join("package")
        );
        std::fs::create_dir_all(top.join("other")).unwrap();
        std::fs::write(top.join("other").join(MANIFEST_FILE), "").unwrap();
        let e = find_root(top, None, MANIFEST_FILE).unwrap_err().0;
        assert!(e.contains("other") && e.contains("package"), "{e}");
        assert_eq!(
            find_root(top, Some("other"), MANIFEST_FILE).unwrap(),
            top.join("other")
        );
        assert!(find_root(top, Some("none"), MANIFEST_FILE).is_err());
    }

    #[test]
    fn assets_match_this_platform_only() {
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        let mine = format!(
            "tool-{}-{arch}.tar.gz",
            if os == "macos" { "darwin" } else { os }
        );
        assert!(asset_matches(&mine), "{mine}");
        assert!(!asset_matches("tool-windows-x86_64.zip"));
        assert!(!asset_matches(&format!("tool-{os}-{arch}.sha256")));
    }
}
