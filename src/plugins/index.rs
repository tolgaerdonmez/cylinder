//! Plugin indexes ("taps"): a directory, `github:` repository or archive holding
//! `cylinder-index.toml`, recorded in the owner config as `[indexes.<name>] source = "..."`.
//!
//! ```toml
//! [plugins.hetzner]
//! description = "Hetzner Cloud tokens"
//! publisher = "acme"                 # informative; signatures stay on the plugins
//!
//! [[plugins.hetzner.versions]]
//! version = "1.2.0"
//! source = "github:acme/cylinder-hetzner@v1.2.0"
//! hash = "sha256:…"                  # the tree hash an install must fetch
//! ```
//!
//! `cy plugin add hetzner[@1.2.0]` installs through the indexes and refuses a tree whose hash
//! differs from the entry's. Indexes are fetched on use; nothing about them is cached.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;

use cylinder_plugin_sdk::manifest::is_plugin_name;
use serde::{Deserialize, Serialize};

use super::sources::{Fetcher, Source, SourceError, find_root};
use super::trust::OwnerConfig;

/// The index file name.
pub const INDEX_FILE: &str = "cylinder-index.toml";

fn fail(message: impl Into<String>) -> SourceError {
    SourceError(message.into())
}

/// One version of an indexed plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Version {
    /// The plugin's version.
    pub version: String,
    /// Where to fetch it (not an index name, not a relative path).
    pub source: String,
    /// The tree hash the fetch must have.
    pub hash: String,
}

/// An indexed plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// One line about it.
    #[serde(default)]
    pub description: String,
    /// Who publishes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Its versions.
    #[serde(default)]
    pub versions: Vec<Version>,
}

/// A parsed `cylinder-index.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexFile {
    /// Plugin name → entry.
    #[serde(default)]
    pub plugins: BTreeMap<String, Entry>,
}

fn hash_ok(hash: &str) -> bool {
    hash.strip_prefix("sha256:")
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Checks a version's source: an absolute path or a remote source, never an index name or a
/// relative path.
fn source_ok(source: &str) -> Result<(), String> {
    if Path::new(source).is_absolute() {
        return Ok(());
    }
    if !source.contains(':') {
        return Err(format!(
            "`{source}` is a relative path or an index name; index sources must not be"
        ));
    }
    Source::parse(source).map(|_| ()).map_err(|e| e.0)
}

impl IndexFile {
    /// Parses and checks an index file.
    ///
    /// # Errors
    ///
    /// A syntax error, or the first invalid entry.
    pub fn parse(text: &str, file: &str) -> Result<Self, SourceError> {
        let index: Self = toml::from_str(text).map_err(|e| fail(format!("{file}: {e}")))?;
        for (name, entry) in &index.plugins {
            if !is_plugin_name(name) {
                return Err(fail(format!("{file}: `{name}` is not a plugin name")));
            }
            for (i, v) in entry.versions.iter().enumerate() {
                let at = format!("{file}: plugins.{name}.versions.{i}");
                if v.version.trim().is_empty() {
                    return Err(fail(format!("{at}: empty version")));
                }
                if !hash_ok(&v.hash) {
                    return Err(fail(format!("{at}: hash must be sha256:<64 hex digits>")));
                }
                source_ok(&v.source).map_err(|e| fail(format!("{at}: {e}")))?;
            }
        }
        Ok(index)
    }
}

/// Compares versions by dot-separated parts, numerically where both parts are numbers.
#[must_use]
pub fn compare(older: &str, newer: &str) -> Ordering {
    let mut left = older.trim_start_matches('v').split(['.', '-', '+']);
    let mut right = newer.trim_start_matches('v').split(['.', '-', '+']);
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            (Some(lp), Some(rp)) => {
                let by_part = match (lp.parse::<u64>(), rp.parse::<u64>()) {
                    (Ok(ln), Ok(rn)) => ln.cmp(&rn),
                    _ => lp.cmp(rp),
                };
                if by_part != Ordering::Equal {
                    return by_part;
                }
            }
        }
    }
}

impl Entry {
    /// The requested version, or the newest.
    #[must_use]
    pub fn pick(&self, version: Option<&str>) -> Option<&Version> {
        match version {
            Some(v) => self.versions.iter().find(|x| x.version == v),
            None => self
                .versions
                .iter()
                .max_by(|a, b| compare(&a.version, &b.version)),
        }
    }
}

/// A loaded index.
#[derive(Debug, Clone)]
pub struct Index {
    /// Its name in the owner config.
    pub name: String,
    /// Its source.
    pub source: String,
    /// Its content.
    pub file: IndexFile,
}

/// A plugin version found in an index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    /// The index.
    pub index: String,
    /// The plugin.
    pub name: String,
    /// Its description.
    pub description: String,
    /// Its publisher.
    pub publisher: Option<String>,
    /// The version picked.
    pub version: Version,
}

/// Fetches and parses the index `name` at `source`.
///
/// # Errors
///
/// The source is not an index source, cannot be fetched, or holds no valid index.
pub async fn load(fetcher: &Fetcher, name: &str, source: &str) -> Result<Index, SourceError> {
    let file_path = Path::new(source);
    let text = if file_path.is_file() {
        std::fs::read_to_string(file_path).map_err(|e| fail(format!("{source}: {e}")))?
    } else {
        let parsed = Source::parse(source)?;
        if matches!(
            parsed,
            Source::Npm { .. } | Source::PyPi { .. } | Source::Index { .. }
        ) {
            return Err(fail(format!(
                "index `{name}`: `{source}` is not a directory, github: repository or archive"
            )));
        }
        let staged = fetcher.fetch(&parsed).await?;
        let root = find_root(staged.top(), parsed.subdir(), INDEX_FILE)
            .map_err(|e| fail(format!("index `{name}`: {e}")))?;
        let path = root.join(INDEX_FILE);
        std::fs::read_to_string(&path).map_err(|e| fail(format!("{}: {e}", path.display())))?
    };
    let file = IndexFile::parse(&text, &format!("index `{name}`"))?;
    Ok(Index {
        name: name.to_owned(),
        source: source.to_owned(),
        file,
    })
}

/// Every index of the owner config, loaded.
///
/// # Errors
///
/// The first index that cannot be loaded.
pub async fn load_all(fetcher: &Fetcher, config: &OwnerConfig) -> Result<Vec<Index>, SourceError> {
    let mut out = Vec::new();
    for (name, source) in config.indexes() {
        out.push(load(fetcher, &name, &source).await?);
    }
    Ok(out)
}

/// The version of `name` to install: from `index` when given, else from the one index that
/// lists it.
///
/// # Errors
///
/// No index lists it (or that version), several do, or the named index does not exist.
pub fn resolve(
    indexes: &[Index],
    index: Option<&str>,
    name: &str,
    version: Option<&str>,
) -> Result<Found, SourceError> {
    if let Some(wanted) = index
        && !indexes.iter().any(|i| i.name == wanted)
    {
        return Err(fail(format!("there is no index `{wanted}`")));
    }
    let listing: Vec<&Index> = indexes
        .iter()
        .filter(|i| index.is_none_or(|w| i.name == w))
        .filter(|i| i.file.plugins.contains_key(name))
        .collect();
    let idx = match listing.as_slice() {
        [] if indexes.is_empty() => {
            return Err(fail(format!(
                "`{name}` is not a directory and no index is configured; add one with \
                 `cy plugin index add <name> <source>`"
            )));
        }
        [] => return Err(fail(format!("no index lists a plugin `{name}`"))),
        [one] => *one,
        several => {
            return Err(fail(format!(
                "several indexes list `{name}` ({}); name one as <index>/{name}",
                several
                    .iter()
                    .map(|i| i.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
    };
    let entry = &idx.file.plugins[name];
    let picked = entry.pick(version).ok_or_else(|| {
        fail(format!(
            "index `{}` has no version {} of `{name}`",
            idx.name,
            version.unwrap_or("at all")
        ))
    })?;
    Ok(Found {
        index: idx.name.clone(),
        name: name.to_owned(),
        description: entry.description.clone(),
        publisher: entry.publisher.clone(),
        version: picked.clone(),
    })
}

/// The newest version of every indexed plugin whose name or description contains `term`.
#[must_use]
pub fn search(indexes: &[Index], term: Option<&str>) -> Vec<Found> {
    let term = term.map(str::to_lowercase);
    let mut out = Vec::new();
    for idx in indexes {
        for (name, entry) in &idx.file.plugins {
            let hit = term
                .as_deref()
                .is_none_or(|t| name.contains(t) || entry.description.to_lowercase().contains(t));
            if let (true, Some(v)) = (hit, entry.pick(None)) {
                out.push(Found {
                    index: idx.name.clone(),
                    name: name.clone(),
                    description: entry.description.clone(),
                    publisher: entry.publisher.clone(),
                    version: v.clone(),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    const HASH: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

    fn index(name: &str, text: &str) -> Index {
        Index {
            name: name.to_owned(),
            source: "/x".to_owned(),
            file: IndexFile::parse(text, name).unwrap(),
        }
    }

    fn entry(versions: &[&str]) -> String {
        let mut s = "[plugins.hello]\ndescription = \"Says hello\"\n".to_owned();
        for v in versions {
            let _ = write!(
                s,
                "[[plugins.hello.versions]]\nversion = \"{v}\"\nsource = \"github:a/b@{v}\"\n\
                 hash = \"{HASH}\"\n"
            );
        }
        s
    }

    #[test]
    fn newest_version_wins_numerically() {
        assert_eq!(compare("1.10.0", "1.9.3"), Ordering::Greater);
        assert_eq!(compare("v2", "1.99"), Ordering::Greater);
        assert_eq!(compare("1.0", "1.0.1"), Ordering::Less);
        let i = index("main", &entry(&["1.2.0", "1.10.0", "1.9.0"]));
        let found = resolve(std::slice::from_ref(&i), None, "hello", None).unwrap();
        assert_eq!(found.version.version, "1.10.0");
        let pinned = resolve(
            std::slice::from_ref(&i),
            Some("main"),
            "hello",
            Some("1.2.0"),
        );
        assert_eq!(pinned.unwrap().version.version, "1.2.0");
        assert!(resolve(std::slice::from_ref(&i), None, "hello", Some("3.0")).is_err());
    }

    #[test]
    fn ambiguity_needs_a_qualified_name() {
        let both = [index("a", &entry(&["1.0"])), index("b", &entry(&["2.0"]))];
        let e = resolve(&both, None, "hello", None).unwrap_err().0;
        assert!(e.contains("a, b") && e.contains("<index>/hello"), "{e}");
        assert_eq!(
            resolve(&both, Some("b"), "hello", None)
                .unwrap()
                .version
                .version,
            "2.0"
        );
        assert!(resolve(&both, Some("c"), "hello", None).is_err());
    }

    #[test]
    fn invalid_entries_are_rejected() {
        let bad = |source: &str, hash: &str| {
            IndexFile::parse(
                &format!(
                    "[[plugins.x.versions]]\nversion = \"1\"\nsource = \"{source}\"\n\
                     hash = \"{hash}\"\n"
                ),
                "i",
            )
            .unwrap_err()
            .0
        };
        assert!(bad("other-plugin", HASH).contains("index name"));
        assert!(bad("./rel", HASH).contains("relative"));
        assert!(bad("github:a/b", "sha256:12").contains("64 hex"));
        assert!(bad("http://evil.example/p.tgz", HASH).contains("plain http"));
        assert!(IndexFile::parse("[plugins.\"Bad Name\"]\n", "i").is_err());
    }

    #[test]
    fn search_matches_names_and_descriptions() {
        let i = [index("main", &entry(&["1.0", "1.1"]))];
        assert_eq!(search(&i, Some("HELLO"))[0].version.version, "1.1");
        assert_eq!(search(&i, Some("says"))[0].name, "hello");
        assert_eq!(search(&i, Some("nothing")), Vec::new());
        assert_eq!(search(&i, None).len(), 1);
    }
}
