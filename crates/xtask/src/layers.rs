//! Which module and which crate may use which.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::config::{Layer, Rules};
use crate::imports::Import;
use crate::rules::Hit;

/// The module path of a file of the main crate (`src/a/b.rs` is `a::b`).
fn module(path: &str) -> Option<String> {
    let path = path.strip_prefix("src/")?.strip_suffix(".rs")?;
    if path.starts_with("bin/") || path == "main" || path == "lib" {
        return None;
    }
    let path = path.strip_suffix("/mod").unwrap_or(path);
    Some(path.replace('/', "::"))
}

/// The layer of `module`: its position and the entry that matched, the longest one.
fn place<'a>(layers: &'a [Layer], module: &str) -> Option<(usize, &'a str)> {
    let mut best: Option<(usize, &str)> = None;
    for (i, layer) in layers.iter().enumerate() {
        for entry in &layer.modules {
            let inside = module
                .strip_prefix(entry.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"));
            if inside && best.is_none_or(|(_, b)| entry.len() > b.len()) {
                best = Some((i, entry));
            }
        }
    }
    best
}

/// Imports of the main crate that point upward.
pub fn modules(rules: &Rules, path: &str, imports: &[Import]) -> Vec<Hit> {
    let Some(own) = module(path) else {
        return Vec::new();
    };
    if rules.layer.is_empty() {
        return Vec::new();
    }
    let Some((level, _)) = place(&rules.layer, &own) else {
        return vec![Hit::new(
            "layers",
            path,
            1,
            format!("module `{own}` is in no layer; add it to one in quality/rules.toml"),
        )];
    };
    let mut hits = Vec::new();
    for import in imports
        .iter()
        .filter(|i| i.path.first().is_some_and(|p| p == "crate"))
    {
        let target = import.path.get(1..).unwrap_or_default().join("::");
        let Some((other, name)) = place(&rules.layer, &target) else {
            continue;
        };
        if other > level {
            let layer = |i: usize| rules.layer.get(i).map_or("", |l| l.name.as_str());
            hits.push(Hit::new(
                "layers",
                path,
                import.line,
                format!(
                    "`{own}` ({}) uses `{name}` ({}), which is above it; pass the value in, or \
                     move the shared part down",
                    layer(level),
                    layer(other)
                ),
            ));
        }
    }
    hits.dedup_by(|a, b| a.line == b.line && a.text == b.text);
    hits
}

#[derive(serde::Deserialize)]
struct Lock {
    package: Vec<Locked>,
}

#[derive(serde::Deserialize)]
struct Locked {
    name: String,
    #[serde(default)]
    dependencies: Vec<String>,
}

/// Crates whose manifest or lockfile entries break `[crates]`.
///
/// # Errors
///
/// A manifest or the lockfile cannot be read.
pub fn crates(rules: &Rules, root: &Path) -> Result<Vec<Hit>, String> {
    let read =
        |path: &str| std::fs::read_to_string(root.join(path)).map_err(|e| format!("{path}: {e}"));
    let lock: Lock =
        toml::from_str(&read("Cargo.lock")?).map_err(|e| format!("Cargo.lock: {e}"))?;
    let workspace: toml::Table = read("Cargo.toml")?
        .parse()
        .map_err(|e| format!("Cargo.toml: {e}"))?;
    let members = workspace
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .map(|m| format!("{m}/Cargo.toml"));
    let mut manifests = Vec::new();
    for path in std::iter::once("Cargo.toml".to_owned()).chain(members) {
        let table: toml::Table = read(&path)?.parse().map_err(|e| format!("{path}: {e}"))?;
        manifests.push((path, table));
    }
    Ok(manifests
        .iter()
        .flat_map(|(path, table)| manifest(rules, path, table, &lock))
        .collect())
}

/// The names of the dependencies of a manifest, for building and running it.
fn dependencies(table: &toml::Table) -> BTreeSet<String> {
    let mut tables = vec![table.get("dependencies")];
    if let Some(targets) = table.get("target").and_then(toml::Value::as_table) {
        tables.extend(targets.values().map(|t| t.get("dependencies")));
    }
    tables
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
        .flat_map(|t| t.keys().cloned())
        .collect()
}

fn manifest(rules: &Rules, path: &str, table: &toml::Table, lock: &Lock) -> Vec<Hit> {
    let name = table
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(toml::Value::as_str)
        .unwrap_or_default();
    let hit = |text: String| Hit::new("layers", path, 1, text);
    let Some(allowed) = rules.crates.get(name) else {
        return vec![hit(format!(
            "crate `{name}` is not in quality/rules.toml; say there what it may use"
        ))];
    };
    let direct = dependencies(table);
    let mut hits: Vec<Hit> = direct
        .iter()
        .filter(|d| rules.crates.contains_key(*d) && !allowed.uses.contains(d))
        .map(|d| {
            hit(format!(
                "`{name}` may not depend on `{d}` (quality/rules.toml)"
            ))
        })
        .collect();
    let graph: BTreeMap<&str, Vec<&str>> = lock.package.iter().fold(BTreeMap::new(), |mut g, p| {
        let names = p.dependencies.iter().filter_map(|d| d.split(' ').next());
        g.entry(p.name.as_str())
            .or_insert_with(Vec::new)
            .extend(names);
        g
    });
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut open: Vec<&str> = direct.iter().map(String::as_str).collect();
    while let Some(next) = open.pop() {
        if seen.insert(next) {
            open.extend(graph.get(next).into_iter().flatten());
        }
    }
    hits.extend(
        allowed
            .never
            .iter()
            .filter(|n| seen.contains(n.as_str()))
            .map(|n| {
                hit(format!(
                    "`{name}` pulls in `{n}`, which quality/rules.toml forbids"
                ))
            }),
    );
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::imports;
    use crate::source::Source;

    fn rules() -> Rules {
        toml::from_str(
            r#"
            [[layer]]
            name = "base"
            modules = ["clock", "privileged"]
            [[layer]]
            name = "front"
            modules = ["cli", "privileged::server"]
            [crates.low]
            uses = []
            never = ["tokio"]
            [crates.high]
            uses = ["low"]
            "#,
        )
        .unwrap()
    }

    fn hits(path: &str, text: &str) -> Vec<String> {
        let source = Source::parse(path, text).unwrap();
        modules(&rules(), path, &imports(&source.tokens))
            .into_iter()
            .map(|h| h.text)
            .collect()
    }

    #[test]
    fn an_import_upward_is_reported() {
        let found = hits("src/clock.rs", "use crate::cli::run;");
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("`clock` (base) uses `cli` (front)"));
        assert_eq!(
            hits("src/cli.rs", "use crate::clock::Clock;"),
            [] as [std::string::String; 0]
        );
    }

    #[test]
    fn the_longest_entry_places_a_module() {
        assert_eq!(
            hits("src/clock.rs", "use crate::privileged::active;"),
            [] as [std::string::String; 0]
        );
        assert_eq!(
            hits("src/clock.rs", "use crate::privileged::server::run;").len(),
            1
        );
        assert_eq!(
            hits("src/privileged/server.rs", "use crate::cli::run;"),
            [] as [std::string::String; 0]
        );
    }

    #[test]
    fn a_new_module_needs_a_layer() {
        assert!(hits("src/fresh.rs", "")[0].contains("is in no layer"));
    }

    #[test]
    fn crates_keep_to_their_list() {
        let lock: Lock = toml::from_str(
            r#"
            [[package]]
            name = "serde"
            dependencies = ["tokio 1.0.0"]
            [[package]]
            name = "tokio"
            "#,
        )
        .unwrap();
        let run = |text: &str| -> Vec<String> {
            manifest(&rules(), "x/Cargo.toml", &text.parse().unwrap(), &lock)
                .into_iter()
                .map(|h| h.text)
                .collect()
        };
        let up = run("package.name = \"low\"\ndependencies.high = \"1\"");
        assert_eq!(up, ["`low` may not depend on `high` (quality/rules.toml)"]);
        let through = run("package.name = \"low\"\ndependencies.serde = \"1\"");
        assert_eq!(
            through,
            ["`low` pulls in `tokio`, which quality/rules.toml forbids"]
        );
        assert_eq!(
            run("package.name = \"high\"\ndependencies.low = \"1\""),
            [] as [std::string::String; 0]
        );
        assert!(run("package.name = \"new\"")[0].contains("is not in quality/rules.toml"));
    }
}
