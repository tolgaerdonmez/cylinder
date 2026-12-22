//! `quality/baseline.toml`: how often each old file breaks a rule. The numbers only go down.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::rules::{Hit, RULES};

/// Rule, then file, then how often.
pub type Counts = BTreeMap<String, BTreeMap<String, usize>>;

const HEADER: &str = "\
# How often old code breaks each rule of `cargo xtask check` (quality/rules.toml, AGENTS.md).
# Written by `cargo xtask lower`. The numbers only go down: never raise one to make a check pass.
";

/// Reads the file's text.
///
/// # Errors
///
/// Not the expected TOML.
pub fn parse(text: &str) -> Result<Counts, String> {
    toml::from_str(text).map_err(|e| format!("quality/baseline.toml: {e}"))
}

/// The file's text for `counts`.
pub fn render(counts: &Counts) -> String {
    let mut out = HEADER.to_owned();
    for (rule, files) in counts {
        let _ = writeln!(out, "\n[{rule}]");
        for (path, n) in files {
            let _ = writeln!(out, "\"{path}\" = {n}");
        }
    }
    out
}

/// Counts `hits` by rule and file; every rule is there, also with nothing.
pub fn count(hits: &[Hit]) -> Counts {
    let mut counts: Counts = RULES
        .iter()
        .map(|(rule, _)| ((*rule).to_owned(), BTreeMap::new()))
        .collect();
    for hit in hits {
        let files = counts.entry(hit.rule.to_owned()).or_default();
        *files.entry(hit.path.clone()).or_default() += hit.weight;
    }
    counts
}

/// What differs from the baseline: new hits, and numbers that can be lowered.
pub fn compare(hits: &[Hit], old: &Counts) -> Vec<String> {
    let now = count(hits);
    let mut out = Vec::new();
    let get = |counts: &Counts, rule: &str, path: &str| {
        counts
            .get(rule)
            .and_then(|f| f.get(path))
            .copied()
            .unwrap_or(0)
    };
    for (rule, files) in &now {
        for (path, n) in files {
            let before = get(old, rule, path);
            if *n <= before {
                continue;
            }
            let known = if before > 0 {
                format!(" (the baseline has {before} here, this is {n})")
            } else {
                String::new()
            };
            for hit in hits.iter().filter(|h| h.rule == rule && h.path == *path) {
                out.push(format!("{path}:{}: [{rule}] {}{known}", hit.line, hit.text));
            }
        }
    }
    for (rule, files) in old {
        for (path, before) in files {
            let n = get(&now, rule, path);
            if n < *before {
                out.push(format!(
                    "{path}: [{rule}] is down from {before} to {n}: run `cargo xtask lower` and commit it"
                ));
            }
        }
    }
    out
}

/// The baseline after a clean-up: lower numbers are taken over, higher ones are not. A rule the
/// baseline does not know yet is recorded as it is.
pub fn lower(hits: &[Hit], old: &Counts) -> Counts {
    let mut now = count(hits);
    for (rule, files) in &mut now {
        if let Some(before) = old.get(rule) {
            files.retain(|path, n| {
                *n = (*n).min(before.get(path).copied().unwrap_or(0));
                *n > 0
            });
        }
    }
    now
}

/// Rules whose total is higher than on the base branch. Moving code between files is fine.
pub fn raised(now: &Counts, base: &Counts) -> Vec<String> {
    let total = |c: &Counts, rule: &str| c.get(rule).map(|f| f.values().sum::<usize>());
    base.keys()
        .filter_map(|rule| {
            let (before, after) = (total(base, rule)?, total(now, rule));
            match after {
                None => Some(format!("quality/baseline.toml: [{rule}] was removed")),
                Some(n) if n > before => Some(format!(
                    "quality/baseline.toml: [{rule}] went up from {before} to {n}; it only goes down"
                )),
                Some(_) => None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(n: usize) -> Vec<Hit> {
        (1..=n)
            .map(|line| Hit::new("print", "src/a.rs", line, "x"))
            .collect()
    }

    #[test]
    fn a_new_hit_fails_and_an_old_one_does_not() {
        let old = count(&hits(2));
        assert_eq!(compare(&hits(2), &old), [] as [std::string::String; 0]);
        assert_eq!(compare(&hits(3), &old).len(), 3, "all places are shown");
        assert_eq!(compare(&hits(1), &count(&[])), ["src/a.rs:1: [print] x"]);
    }

    #[test]
    fn a_fixed_hit_must_be_taken_out_of_the_baseline() {
        let old = count(&hits(2));
        assert!(compare(&hits(1), &old)[0].contains("down from 2 to 1"));
        assert_eq!(lower(&hits(1), &old), count(&hits(1)));
    }

    #[test]
    fn lowering_never_raises() {
        let old = count(&hits(1));
        assert_eq!(lower(&hits(3), &old), old);
        assert_eq!(
            lower(&hits(3), &Counts::new()),
            count(&hits(3)),
            "a new rule is recorded"
        );
    }

    #[test]
    fn the_base_branch_catches_a_raised_number() {
        assert_eq!(raised(&count(&hits(3)), &count(&hits(2))).len(), 1);
        assert_eq!(raised(&Counts::new(), &count(&hits(2))).len(), RULES.len());
        assert_eq!(
            raised(&count(&hits(1)), &count(&hits(2))),
            [] as [std::string::String; 0]
        );
        assert_eq!(
            raised(&count(&hits(1)), &Counts::new()),
            [] as [std::string::String; 0]
        );
    }

    #[test]
    fn the_file_round_trips() {
        let counts = count(&hits(2));
        assert_eq!(parse(&render(&counts)).unwrap(), counts);
    }
}
