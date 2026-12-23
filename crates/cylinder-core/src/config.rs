//! TOML configuration layers and the plugin catalog.
//!
//! Layers are plain TOML. Nothing in a value is evaluated, interpolated or executed: `${HOME}`,
//! `$(cmd)` and `!!js ...` reach a plugin as the literal strings they are. Later layers override
//! earlier ones per field. A plugin is configured as `[plugins.<name>]` with an optional
//! `enabled` (default `true`) and its settings under `[plugins.<name>.config]`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use toml::de::{DeTable, DeValue};

use crate::plugin::{Plugin, PluginSpec};
use crate::runtime::{Ctx, FiberHandle};

/// A configuration error located by file, line and key path where possible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// The layer's file (or label).
    pub file: Option<String>,
    /// The 1-based line.
    pub line: Option<usize>,
    /// The dotted key path, such as `plugins.github.config.timeout`.
    pub path: String,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.file, self.line) {
            (Some(file), Some(line)) => write!(f, "{file}:{line}: ")?,
            (Some(file), None) => write!(f, "{file}: ")?,
            _ => {}
        }
        if !self.path.is_empty() {
            write!(f, "`{}`: ", self.path)?;
        }
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

struct Layer {
    file: String,
    text: String,
    table: toml::Table,
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

/// Configuration merged from ordered layers (earliest = lowest precedence).
pub struct ConfigSet {
    layers: Vec<Layer>,
    merged: toml::Table,
}

impl std::fmt::Debug for ConfigSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigSet")
            .field(
                "layers",
                &self.layers.iter().map(|l| &l.file).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

pub(crate) fn merge(into: &mut toml::Table, from: &toml::Table) {
    for (key, value) in from {
        match (into.get_mut(key), value) {
            (Some(toml::Value::Table(a)), toml::Value::Table(b)) => merge(a, b),
            _ => {
                into.insert(key.clone(), value.clone());
            }
        }
    }
}

impl ConfigSet {
    /// Parses layers given as `(file label, TOML text)`, lowest precedence first.
    ///
    /// # Errors
    ///
    /// A TOML syntax error, located by file and line.
    pub fn from_sources<S: AsRef<str>>(sources: &[(S, S)]) -> Result<Self, ConfigError> {
        let mut layers = Vec::new();
        let mut merged = toml::Table::new();
        for (file, text) in sources {
            let (file, text) = (file.as_ref().to_owned(), text.as_ref().to_owned());
            let table: toml::Table = toml::from_str(&text).map_err(|e| ConfigError {
                line: e.span().map(|s| line_of(&text, s.start)),
                file: Some(file.clone()),
                path: String::new(),
                message: e.message().to_owned(),
            })?;
            merge(&mut merged, &table);
            layers.push(Layer { file, text, table });
        }
        Ok(Self { layers, merged })
    }

    /// Reads layers from files, lowest precedence first; a missing file is skipped.
    ///
    /// # Errors
    ///
    /// An unreadable file, or a TOML syntax error located by file and line.
    pub fn from_files(paths: &[&Path]) -> Result<Self, ConfigError> {
        let mut sources = Vec::new();
        for path in paths {
            match std::fs::read_to_string(path) {
                Ok(text) => sources.push((path.display().to_string(), text)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(ConfigError {
                        file: Some(path.display().to_string()),
                        line: None,
                        path: String::new(),
                        message: e.to_string(),
                    });
                }
            }
        }
        Self::from_sources(&sources)
    }

    /// The merged table.
    #[must_use]
    pub fn merged(&self) -> &toml::Table {
        &self.merged
    }

    /// Deserializes the merged value at the dotted `path` (an absent path reads as an empty table).
    ///
    /// # Errors
    ///
    /// A validation error located by the highest-precedence layer that defines the failing key.
    pub fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ConfigError> {
        let segments: Vec<String> = path
            .split('.')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let mut value = toml::Value::Table(self.merged.clone());
        for segment in &segments {
            value = match value {
                toml::Value::Table(mut t) => t
                    .remove(segment)
                    .unwrap_or_else(|| toml::Value::Table(toml::Table::new())),
                other => {
                    return Err(self.locate(
                        &segments,
                        format!("expected a table, found {}", other.type_str()),
                    ));
                }
            };
        }
        serde_path_to_error::deserialize(value).map_err(|e| {
            let mut full = segments.clone();
            full.extend(e.path().iter().filter_map(|s| match s {
                serde_path_to_error::Segment::Map { key } => Some(key.clone()),
                serde_path_to_error::Segment::Seq { index } => Some(index.to_string()),
                _ => None,
            }));
            self.locate(&full, e.into_inner().message().to_owned())
        })
    }

    /// Builds an error for `path`, pointing at the highest-precedence layer that defines the
    /// longest prefix of it.
    fn locate(&self, path: &[String], message: String) -> ConfigError {
        let mut best: Option<(usize, &Layer, usize)> = None;
        for layer in self.layers.iter().rev() {
            let Ok(root) = DeTable::parse(&layer.text) else {
                continue;
            };
            let mut depth = 0;
            let mut span = None;
            let mut current: Option<&DeValue<'_>> = None;
            for segment in path {
                let found = match current {
                    None => root
                        .get_ref()
                        .iter()
                        .find(|(k, _)| k.get_ref() == segment)
                        .map(|(_, v)| v),
                    Some(value) => match segment.parse::<usize>() {
                        Ok(i) if value.as_array().is_some() => value.get(i),
                        _ => value.get(segment.as_str()),
                    },
                };
                match found {
                    Some(v) => {
                        depth += 1;
                        span = Some(v.span().start);
                        current = Some(v.get_ref());
                    }
                    None => break,
                }
            }
            if let Some(offset) = span
                && best.is_none_or(|(d, _, _)| depth > d)
            {
                best = Some((depth, layer, line_of(&layer.text, offset)));
            }
            if depth == path.len() {
                break;
            }
        }
        ConfigError {
            file: best.map(|(_, l, _)| l.file.clone()),
            line: best.map(|(_, _, line)| line),
            path: path.join("."),
            message,
        }
    }

    /// The `(name, enabled)` of every configured plugin, sorted by name.
    ///
    /// # Errors
    ///
    /// A non-table plugin entry or a non-boolean `enabled`.
    pub fn plugins(&self) -> Result<Vec<(String, bool)>, ConfigError> {
        let Some(plugins) = self.merged.get("plugins") else {
            return Ok(Vec::new());
        };
        let Some(plugins) = plugins.as_table() else {
            return Err(self.locate(&["plugins".to_owned()], "expected a table".to_owned()));
        };
        let mut out = Vec::new();
        for (name, entry) in plugins {
            let path = vec!["plugins".to_owned(), name.clone()];
            let Some(entry) = entry.as_table() else {
                return Err(self.locate(&path, "expected a table".to_owned()));
            };
            let enabled = match entry.get("enabled") {
                None => true,
                Some(toml::Value::Boolean(b)) => *b,
                Some(_) => {
                    let mut p = path.clone();
                    p.push("enabled".to_owned());
                    return Err(self.locate(&p, "expected a boolean".to_owned()));
                }
            };
            out.push((name.clone(), enabled));
        }
        Ok(out)
    }

    /// This set with one more layer, of highest precedence, holding `config` under
    /// `[plugins.<plugin>.config]` and labelled `file`.
    fn with_plugin_config(
        &self,
        file: &str,
        plugin: &str,
        config: &toml::Table,
    ) -> Result<Self, ConfigError> {
        let mut entry = toml::Table::new();
        entry.insert("config".to_owned(), toml::Value::Table(config.clone()));
        let mut plugins = toml::Table::new();
        plugins.insert(plugin.to_owned(), toml::Value::Table(entry));
        let mut root = toml::Table::new();
        root.insert("plugins".to_owned(), toml::Value::Table(plugins));
        let text = toml::to_string(&root).map_err(|e| ConfigError {
            file: Some(file.to_owned()),
            line: None,
            path: format!("plugins.{plugin}.config"),
            message: e.to_string(),
        })?;
        let mut sources: Vec<(String, String)> = self
            .layers
            .iter()
            .map(|l| (l.file.clone(), l.text.clone()))
            .collect();
        sources.push((file.to_owned(), text));
        Self::from_sources(&sources)
    }

    fn file_defining(&self, path: &[&str]) -> Option<String> {
        self.layers.iter().rev().find_map(|layer| {
            let mut table = &layer.table;
            for (i, segment) in path.iter().enumerate() {
                match table.get(*segment) {
                    Some(toml::Value::Table(t)) => table = t,
                    Some(_) if i + 1 == path.len() => return Some(layer.file.clone()),
                    _ => return None,
                }
            }
            Some(layer.file.clone())
        })
    }
}

type Build = Box<dyn Fn(&ConfigSet) -> Result<PluginSpec, ConfigError> + Send + Sync>;

struct Entry {
    provides: Vec<&'static str>,
    schema: serde_json::Value,
    build: Build,
}

/// The plugins a host knows how to load from configuration.
#[derive(Default)]
pub struct Catalog {
    entries: BTreeMap<&'static str, Entry>,
}

impl std::fmt::Debug for Catalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Catalog")
            .field("plugins", &self.entries.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Catalog {
    /// An empty catalog.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a typed plugin.
    pub fn register<P: Plugin>(&mut self) {
        let schema = serde_json::to_value(schemars::schema_for!(P::Config)).unwrap_or_default();
        self.entries.insert(
            P::NAME,
            Entry {
                provides: P::provides().to_vec(),
                schema,
                build: Box::new(|set: &ConfigSet| {
                    let config: P::Config = set.get(&format!("plugins.{}.config", P::NAME))?;
                    Ok(PluginSpec::of::<P>(config))
                }),
            },
        );
    }

    /// The JSON Schema of a plugin's config.
    #[must_use]
    pub fn schema(&self, name: &str) -> Option<&serde_json::Value> {
        self.entries.get(name).map(|e| &e.schema)
    }

    /// The JSON Schema of `T`, for configs a host reads itself.
    #[must_use]
    pub fn schema_of<T: JsonSchema>() -> serde_json::Value {
        serde_json::to_value(schemars::schema_for!(T)).unwrap_or_default()
    }

    /// The names of the plugins in the catalog, sorted.
    #[must_use]
    pub fn names(&self) -> Vec<&'static str> {
        self.entries.keys().copied().collect()
    }

    /// Every service the plugins in the catalog provide.
    #[must_use]
    pub fn provides(&self) -> Vec<&'static str> {
        self.entries
            .values()
            .flat_map(|e| e.provides.iter().copied())
            .collect()
    }

    /// Validates every enabled plugin's config, then loads them in name order into `ctx`'s scope.
    /// Config intercepted by `ctx` (see [`Ctx::intercept`]) is merged over the set's config as
    /// the highest-precedence layer, labelled `intercept <plugin>`.
    /// Nothing starts if any config is invalid or names an unknown plugin.
    ///
    /// # Errors
    ///
    /// The first invalid or unknown entry, located by file (or intercept) and line.
    pub async fn load(&self, ctx: &Ctx, set: &ConfigSet) -> Result<Vec<FiberHandle>, ConfigError> {
        for (name, entry) in &self.entries {
            ctx.shared_declare(name, &entry.provides);
        }
        let mut specs = Vec::new();
        for (name, enabled) in set.plugins()? {
            let Some(entry) = self.entries.get(name.as_str()) else {
                return Err(ConfigError {
                    file: set.file_defining(&["plugins", &name]),
                    line: None,
                    path: format!("plugins.{name}"),
                    message: format!("unknown plugin `{name}`"),
                });
            };
            if enabled {
                let spec = match ctx.intercepted(&name) {
                    Some(config) => (entry.build)(&set.with_plugin_config(
                        &format!("intercept {name}"),
                        &name,
                        &config,
                    )?)?,
                    None => (entry.build)(set)?,
                };
                specs.push(spec);
            }
        }
        let mut handles = Vec::new();
        for spec in specs {
            handles.push(ctx.load(spec).await);
        }
        Ok(handles)
    }
}

impl Ctx {
    fn shared_declare(&self, plugin: &str, provides: &[&'static str]) {
        let mut state = self.shared.lock();
        state.declare(plugin, provides);
    }
}
