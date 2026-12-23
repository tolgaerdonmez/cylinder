//! The project's own rules: what clippy cannot say about this code.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::config::Rules;
use crate::imports::{Import, imports};
use crate::layers;
use crate::source::Source;

/// Every rule with the sentence that says what it is for.
pub const RULES: &[(&str, &str)] = &[
    (
        "layers",
        "modules and crates use only what stands below them",
    ),
    (
        "pure",
        "the kernel and the approval checks have no I/O and no clock",
    ),
    (
        "crate-root",
        "every library and program switches on the no-panic lints",
    ),
    (
        "print",
        "output goes through src/output.rs, which removes secrets",
    ),
    (
        "child-env",
        "a child program gets a hardened or cleared environment",
    ),
    (
        "clock",
        "time comes from the injected clock, so that tests can move it",
    ),
    (
        "raw-write",
        "files are written through src/fsutil.rs: private, atomic, no symlinks",
    ),
    ("temp-path", "a temporary file has a name nobody can guess"),
    ("secret-debug", "a type that holds a secret has no `Debug`"),
    (
        "dropped-result",
        "`let _ =` on a call says in a comment why the result does not matter",
    ),
    ("duplicate-body", "a function is not copied"),
    (
        "unused-public",
        "a public function has a caller outside the tests",
    ),
    (
        "long-file",
        "a file stays under 1000 lines, its tests not counted",
    ),
];

/// Lines a file may have.
const MAX_LINES: usize = 1000;
/// Long files are counted in steps, so that a small edit does not touch the baseline.
const LINE_STEP: usize = 50;
/// Copies shorter than this many tokens are left alone.
const MIN_COPY: usize = 40;

/// One place that breaks a rule.
#[derive(Debug, Clone)]
pub struct Hit {
    pub rule: &'static str,
    pub path: String,
    pub line: usize,
    pub text: String,
    /// How much it adds to the file's number.
    pub weight: usize,
}

impl Hit {
    pub fn new(rule: &'static str, path: &str, line: usize, text: impl Into<String>) -> Self {
        Self {
            rule,
            path: path.to_owned(),
            line,
            text: text.into(),
            weight: 1,
        }
    }
}

/// Runs every rule over `sources`; written exceptions are taken out, useless ones reported.
pub fn check(rules: &Rules, sources: &[Source]) -> Vec<Hit> {
    let mut hits = Vec::new();
    for source in sources {
        let imports = imports(&source.tokens);
        hits.extend(layers::modules(rules, &source.path, &imports));
        hits.extend(pure(rules, source, &imports));
        hits.extend(crate_root(rules, source));
        hits.extend(main_crate(source, &imports));
        hits.extend(anywhere(source));
    }
    hits.extend(duplicates(sources));
    hits.extend(unused_public(sources));
    exceptions(rules, sources, hits)
}

fn pure(rules: &Rules, source: &Source, imports: &[Import]) -> Vec<Hit> {
    let mut hits = Vec::new();
    for pure in rules
        .pure
        .iter()
        .filter(|p| source.path.starts_with(&p.path))
    {
        for import in imports {
            if pure
                .banned
                .iter()
                .any(|b| import.starts_with(b) || import.ends_with(b))
            {
                let text = format!(
                    "`{}` in {}: {}",
                    import.path.join("::"),
                    pure.path,
                    pure.reason
                );
                hits.push(Hit::new("pure", &source.path, import.line, text));
            }
        }
    }
    hits
}

fn is_root(path: &str) -> bool {
    path.ends_with("src/lib.rs") || path.ends_with("src/main.rs") || path.contains("src/bin/")
}

fn crate_root(rules: &Rules, source: &Source) -> Option<Hit> {
    let missing: Vec<&str> = rules
        .root_lints
        .iter()
        .map(String::as_str)
        .filter(|lint| !source.tokens.iter().any(|t| t.text == *lint))
        .collect();
    (is_root(&source.path) && !missing.is_empty()).then(|| {
        let text = format!(
            "switch on clippy::{} with #![warn(…)], as in src/lib.rs",
            missing.join(", ")
        );
        Hit::new("crate-root", &source.path, 1, text)
    })
}

/// Rules for the code of `cy` itself.
fn main_crate(source: &Source, imports: &[Import]) -> Vec<Hit> {
    let mut hits = Vec::new();
    if !source.path.starts_with("src/") {
        return hits;
    }
    let mut tokens = source.tokens.iter().filter(|t| !t.test).peekable();
    while let Some(token) = tokens.next() {
        let macro_call = tokens.peek().is_some_and(|t| t.text == "!");
        if macro_call && ["print", "println", "eprint", "eprintln"].contains(&token.text.as_str()) {
            let text = format!(
                "`{}!` skips the removal of secrets; use output::out or output::err",
                token.text
            );
            hits.push(Hit::new("print", &source.path, token.line, text));
        }
    }
    let calls: [(&str, &[&str], &str); 3] = [
        (
            "temp-path",
            &["env::temp_dir"],
            "use `tempfile`: in a shared folder another user can guess a name and take it first",
        ),
        (
            "clock",
            &[
                "SystemTime::now",
                "Timestamp::now",
                "Zoned::now",
                "store::now_ms",
            ],
            "take the time from the injected `Clock`",
        ),
        (
            "raw-write",
            &["fs::write", "File::create", "OpenOptions::new", "fs::copy"],
            "write through crate::fsutil (private mode, atomic, no symlinks)",
        ),
    ];
    for (rule, names, advice) in calls {
        for import in imports
            .iter()
            .filter(|i| names.iter().any(|n| i.ends_with(n)))
        {
            let text = format!("`{}`: {advice}", import.path.join("::"));
            hits.push(Hit::new(rule, &source.path, import.line, text));
        }
    }
    for f in source.functions.iter().filter(|f| !f.test) {
        let starts = f.body.contains("Command : : new");
        if starts && !f.body.contains("harden (") && !f.body.contains("env_clear (") {
            let text = format!(
                "`{}` starts a program with the caller's environment; call privileged::harden, clear it, or say why it needs that",
                f.name
            );
            hits.push(Hit::new("child-env", &source.path, f.line, text));
        }
    }
    hits
}

/// Rules for all code that ships.
fn anywhere(source: &Source) -> Vec<Hit> {
    let mut hits = Vec::new();
    for t in source.types.iter().filter(|t| !t.test) {
        let shown = t.derives.iter().any(|d| d == "Debug");
        if let Some((name, ty)) = t.fields.iter().find(|(n, ty)| shown && holds_secret(n, ty)) {
            let text = format!(
                "`{}` derives Debug and has `{name}: {ty}`; a `{{:?}}` would print it",
                t.name
            );
            hits.push(Hit::new("secret-debug", &source.path, t.line, text));
        }
    }
    for d in source.dropped.iter().filter(|d| !d.test) {
        // Writing to a String cannot fail, and a value without a call is no result.
        let harmless =
            d.value.starts_with("write") || !d.value.contains('(') || d.value.starts_with('(');
        if !harmless && !source.commented(d.line) {
            let text = "a result is dropped; handle it, or say in a comment why it does not matter";
            hits.push(Hit::new("dropped-result", &source.path, d.line, text));
        }
    }
    if source.code_lines > MAX_LINES {
        let text = format!(
            "{} lines without its tests; split it by subject",
            source.code_lines
        );
        hits.push(Hit {
            weight: source.code_lines.div_ceil(LINE_STEP) * LINE_STEP,
            ..Hit::new("long-file", &source.path, 1, text)
        });
    }
    hits
}

/// Whether a field name and type say "secret in clear".
fn holds_secret(name: &str, ty: &str) -> bool {
    const NAMES: &[&str] = &[
        "secret",
        "token",
        "lease",
        "passphrase",
        "password",
        "pem",
        "private_key",
    ];
    let named = NAMES
        .iter()
        .any(|n| name == *n || name.ends_with(&format!("_{n}")));
    named && (ty.contains("String") || ty.contains("u8"))
}

fn duplicates(sources: &[Source]) -> Vec<Hit> {
    let mut first: HashMap<&str, String> = HashMap::new();
    let mut hits = Vec::new();
    for source in sources {
        for f in source.functions.iter().filter(|f| f.size >= MIN_COPY) {
            if let Some(original) = first.get(f.body.as_str()) {
                let text = format!("`{}` is a copy of {original}; share one", f.name);
                hits.push(Hit::new("duplicate-body", &source.path, f.line, text));
            } else {
                first.insert(&f.body, format!("`{}` in {}", f.name, source.path));
            }
        }
    }
    hits
}

fn unused_public(sources: &[Source]) -> Vec<Hit> {
    let mut used: HashMap<&str, (usize, usize)> = HashMap::new();
    for token in sources.iter().flat_map(|s| &s.tokens) {
        let (code, tests) = used.entry(&token.text).or_default();
        *if token.test { tests } else { code } += 1;
    }
    let mut hits = Vec::new();
    for source in sources {
        for (name, line) in &source.public {
            // Its own definition is the one use in code.
            if let Some((1, tests)) = used.get(name.as_str()) {
                let who = if *tests == 0 {
                    "nobody calls"
                } else {
                    "only tests call"
                };
                let text = format!("{who} `{name}`; use it, or remove it");
                hits.push(Hit::new("unused-public", &source.path, *line, text));
            }
        }
    }
    hits
}

/// A `// allow(rule): reason` comment: its line, rule and reason.
fn marker(line: &str) -> Option<(&str, &str)> {
    let (_, rest) = line.split_once("// allow(")?;
    let (rule, reason) = rest.split_once(')')?;
    Some((rule.trim(), reason.trim_start_matches(':').trim()))
}

/// Takes out the hits with a written exception and reports exceptions without use or reason.
fn exceptions(rules: &Rules, sources: &[Source], hits: Vec<Hit>) -> Vec<Hit> {
    let known: HashSet<&str> = RULES.iter().map(|(name, _)| *name).collect();
    let mut problems = Vec::new();
    // (path, rule, line of code) -> line of the comment
    let mut markers: BTreeMap<(String, &str, usize), usize> = BTreeMap::new();
    for source in sources {
        for (i, line) in source.lines.iter().enumerate() {
            let Some((rule, reason)) = marker(line) else {
                continue;
            };
            let Some((rule, _)) = RULES.iter().find(|(name, _)| *name == rule) else {
                continue;
            };
            // A comment line speaks for the first line of code under it.
            let own = line.trim_start().starts_with("//");
            let below = source
                .lines
                .iter()
                .skip(i + 1)
                .take_while(|l| l.trim_start().starts_with("//"));
            let target = if own { i + 2 + below.count() } else { i + 1 };
            if reason.split_whitespace().count() < 3 {
                let text = format!("`allow({rule})` without a reason; write one after the colon");
                problems.push(Hit::new(rule, &source.path, i + 1, text));
            } else {
                markers.insert((source.path.clone(), rule, target), i + 1);
            }
        }
    }
    let mut used_markers = HashSet::new();
    let mut used_allows = HashSet::new();
    let mut left: Vec<Hit> = hits
        .into_iter()
        .filter(|hit| {
            let key = (hit.path.clone(), hit.rule, hit.line);
            if markers.contains_key(&key) {
                used_markers.insert(key);
                return false;
            }
            let allow = rules
                .allow
                .iter()
                .position(|a| a.rule == hit.rule && hit.path.starts_with(&a.path));
            used_allows.extend(allow);
            allow.is_none()
        })
        .collect();
    for (key, line) in &markers {
        let (path, rule, _) = key;
        if !used_markers.contains(key) {
            let name = known.get(rule).copied().unwrap_or("layers");
            let text = format!("`allow({rule})` silences nothing; remove it");
            problems.push(Hit::new(name, path, *line, text));
        }
    }
    for (i, allow) in rules.allow.iter().enumerate() {
        let name = known.get(allow.rule.as_str()).copied().unwrap_or("layers");
        if !used_allows.contains(&i) || allow.reason.split_whitespace().count() < 3 {
            let text = format!(
                "the exception for {} silences nothing or has no reason",
                allow.path
            );
            problems.push(Hit::new(name, "quality/rules.toml", 1, text));
        }
    }
    left.append(&mut problems);
    left
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: [String; 0] = [];

    fn run_with(rules: &str, files: &[(&str, &str)]) -> Vec<String> {
        let sources: Vec<Source> = files
            .iter()
            .map(|(p, t)| Source::parse(p, t).unwrap())
            .collect();
        check(&toml::from_str(rules).unwrap(), &sources)
            .into_iter()
            .map(|h| format!("{} {}:{}", h.rule, h.path, h.line))
            .collect()
    }

    fn run(path: &str, text: &str) -> Vec<String> {
        run_with("", &[(path, text)])
    }

    #[test]
    fn pure_code_has_no_clock_and_no_files() {
        let rules = "[[pure]]\npath = \"src/kernel/\"\nbanned = [\"std::fs\", \"SystemTime::now\"]\nreason = \"r\"";
        let text = "use std::fs;\nfn f() { std::time::SystemTime::now(); }";
        assert_eq!(
            run_with(rules, &[("src/kernel/a.rs", text)]),
            [
                "pure src/kernel/a.rs:1",
                "pure src/kernel/a.rs:2",
                "clock src/kernel/a.rs:2"
            ]
        );
        let direct = run_with(
            rules,
            &[("src/kernel/a.rs", "fn f() { std::fs::read(p); }")],
        );
        assert_eq!(direct, ["pure src/kernel/a.rs:1"]);
    }

    #[test]
    fn a_root_switches_on_the_lints() {
        let rules = "root_lints = [\"unwrap_used\"]";
        assert_eq!(
            run_with(rules, &[("crates/a/src/lib.rs", "")]),
            ["crate-root crates/a/src/lib.rs:1"]
        );
        let on = "#![warn(clippy::unwrap_used)]";
        assert_eq!(
            run_with(
                rules,
                &[("crates/a/src/lib.rs", on), ("crates/a/src/b.rs", "")]
            ),
            NONE
        );
    }

    #[test]
    fn printing_time_and_files_are_found_in_the_main_crate_only() {
        let text = "fn f() {\n println!(\"x\");\n jiff::Timestamp::now();\n std::fs::write(a, b);\n std::env::temp_dir();\n}";
        assert_eq!(
            run("src/a.rs", text),
            [
                "print src/a.rs:2",
                "temp-path src/a.rs:5",
                "clock src/a.rs:3",
                "raw-write src/a.rs:4"
            ]
        );
        assert_eq!(run("crates/cylinder-hub/src/a.rs", text), NONE);
        assert_eq!(
            run(
                "src/a.rs",
                &format!("#[cfg(test)]\nmod tests {{\n{text}\n}}")
            ),
            NONE
        );
    }

    #[test]
    fn a_child_program_needs_a_clean_environment() {
        assert_eq!(
            run("src/a.rs", "fn f() { Command::new(\"git\").output(); }"),
            ["child-env src/a.rs:1"]
        );
        assert_eq!(
            run("src/a.rs", "fn f() { harden(&mut Command::new(\"git\")); }"),
            NONE
        );
        assert_eq!(
            run("src/a.rs", "fn f() { Command::new(\"git\").env_clear(); }"),
            NONE
        );
    }

    #[test]
    fn a_secret_has_no_debug() {
        let hit = "#[derive(Clone, Debug)]\nstruct A { access_token: Option<String> }";
        assert_eq!(run("src/a.rs", hit), ["secret-debug src/a.rs:2"]);
        assert_eq!(
            run("src/a.rs", "#[derive(Clone)]\nstruct A { token: String }"),
            NONE
        );
        assert_eq!(
            run(
                "src/a.rs",
                "#[derive(Debug)]\nstruct A { token_count: u32, lease_hash: String }"
            ),
            NONE
        );
        let variant = "#[derive(Debug)]\nenum Op { End { lease: String } }";
        assert_eq!(run("src/a.rs", variant), ["secret-debug src/a.rs:2"]);
    }

    #[test]
    fn a_dropped_result_needs_a_comment() {
        assert_eq!(
            run("src/a.rs", "fn f() {\n let _ = save();\n}"),
            ["dropped-result src/a.rs:2"]
        );
        assert_eq!(
            run("src/a.rs", "fn f() {\n // best effort\n let _ = save();\n}"),
            NONE
        );
        assert_eq!(
            run(
                "src/a.rs",
                "fn f() {\n let _ = write!(s, \"x\");\n let _ = unused;\n}"
            ),
            NONE
        );
    }

    #[test]
    fn copies_and_unused_functions() {
        let body = "{ let mut n = 0; for i in 0..10 { n += i * 2; if n > 5 { n -= 1; } } let k = n + 1; k * 2 + n }";
        let (a, b) = (
            format!("fn a() -> u32 {body}"),
            format!("fn b() -> u32 {body}"),
        );
        let found = run_with("", &[("src/a.rs", &a), ("src/b.rs", &b)]);
        assert_eq!(found, ["duplicate-body src/b.rs:1"]);
        let test = "#[test] fn t() { lonely(); }";
        let found = run_with(
            "",
            &[("src/a.rs", "pub fn lonely() {}"), ("tests/t.rs", test)],
        );
        assert_eq!(found, ["unused-public src/a.rs:1"]);
        assert_eq!(run("src/a.rs", "pub fn used() {}\nfn g() { used() }"), NONE);
    }

    #[test]
    fn long_files_count_in_steps() {
        let source = Source::parse("src/a.rs", &"\n".repeat(1001)).unwrap();
        let hits = check(&Rules::default(), &[source]);
        assert_eq!((hits[0].rule, hits[0].weight), ("long-file", 1050));
        assert_eq!(run("src/a.rs", &"\n".repeat(1000)), NONE);
        let tests = format!("#[cfg(test)]\nmod tests {{{}}}", "\n".repeat(2000));
        assert_eq!(run("src/a.rs", &tests), NONE);
    }

    #[test]
    fn exceptions_need_a_reason_and_a_use() {
        let ok = "fn f() {\n // allow(print): the shell reads this line\n println!(\"x\");\n}";
        assert_eq!(run("src/a.rs", ok), NONE);
        let bare = "fn f() {\n // allow(print)\n println!(\"x\");\n}";
        assert_eq!(
            run("src/a.rs", bare),
            ["print src/a.rs:3", "print src/a.rs:2"]
        );
        let stale = "fn f() {\n // allow(print): the shell reads this line\n g();\n}";
        assert_eq!(run("src/a.rs", stale), ["print src/a.rs:2"]);
        let rules =
            "[[allow]]\nrule = \"print\"\npath = \"src/a.rs\"\nreason = \"it is the printer\"";
        assert_eq!(
            run_with(rules, &[("src/a.rs", "fn f() { println!(\"x\"); }")]),
            NONE
        );
        assert_eq!(
            run_with(rules, &[("src/b.rs", "")]),
            ["print quality/rules.toml:1"]
        );
    }
}
