//! `quality/rules.toml`: the layers, the pure parts and the written exceptions.

use std::collections::BTreeMap;

use serde::Deserialize;

/// The whole file.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    /// Lints every library and program root must switch on.
    #[serde(default)]
    pub root_lints: Vec<String>,
    /// The layers of the main crate, lowest first.
    #[serde(default)]
    pub layer: Vec<Layer>,
    /// What each workspace crate may depend on.
    #[serde(default)]
    pub crates: BTreeMap<String, Crate>,
    /// Code that may not reach the outside.
    #[serde(default)]
    pub pure: Vec<Pure>,
    /// Files a rule does not apply to.
    #[serde(default)]
    pub allow: Vec<Allow>,
}

/// Modules that may use each other and everything below.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub name: String,
    /// `a` or `a::b`; the longest match decides where a file belongs.
    pub modules: Vec<String>,
}

/// One crate's dependencies.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Crate {
    /// The workspace crates it may name.
    pub uses: Vec<String>,
    /// Crates it may not pull in, not even through another one.
    #[serde(default)]
    pub never: Vec<String>,
}

/// A part of the tree without I/O.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pure {
    pub path: String,
    pub banned: Vec<String>,
    pub reason: String,
}

/// A file or folder a rule leaves alone.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allow {
    pub rule: String,
    pub path: String,
    pub reason: String,
}
