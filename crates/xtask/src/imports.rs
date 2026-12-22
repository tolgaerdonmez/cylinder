//! Every path a file names (`crate::a::b`, `std::fs::write`), from its tokens, with `use` groups
//! expanded.

use crate::source::Token;

/// A path and the line it stands on.
pub struct Import {
    pub path: Vec<String>,
    pub line: usize,
}

impl Import {
    /// Whether the path ends with `tail` (`Command::new`).
    pub fn ends_with(&self, tail: &str) -> bool {
        let tail: Vec<&str> = tail.split("::").collect();
        self.path.len() >= tail.len()
            && self
                .path
                .iter()
                .rev()
                .zip(tail.iter().rev())
                .all(|(a, b)| a == b)
    }

    /// Whether the path is `head` or inside it (`std::fs`).
    pub fn starts_with(&self, head: &str) -> bool {
        let mut own = self.path.iter();
        head.split("::").all(|h| own.next().is_some_and(|o| o == h))
    }
}

/// The paths in the tokens that are not test code.
pub fn imports(tokens: &[Token]) -> Vec<Import> {
    let tokens: Vec<&Token> = tokens.iter().filter(|t| !t.test).collect();
    let mut out = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        if is_name(&tokens, at) && separator(&tokens, at + 1) {
            at = path(&tokens, at, &mut Vec::new(), &mut out);
        } else {
            at += 1;
        }
    }
    out
}

fn text<'a>(tokens: &[&'a Token], at: usize) -> &'a str {
    tokens.get(at).map_or("", |t| t.text.as_str())
}

fn is_name(tokens: &[&Token], at: usize) -> bool {
    text(tokens, at).starts_with(|c: char| c.is_alphabetic() || c == '_')
}

fn separator(tokens: &[&Token], at: usize) -> bool {
    text(tokens, at) == ":" && text(tokens, at + 1) == ":"
}

/// Reads the path at `at` under `prefix`; returns where reading goes on.
fn path(
    tokens: &[&Token],
    mut at: usize,
    prefix: &mut Vec<String>,
    out: &mut Vec<Import>,
) -> usize {
    let depth = prefix.len();
    let line = tokens.get(at).map_or(0, |t| t.line);
    loop {
        if text(tokens, at) == "{" {
            at += 1;
            while at < tokens.len() && text(tokens, at) != "}" {
                if is_name(tokens, at) || text(tokens, at) == "{" {
                    at = path(tokens, at, prefix, out);
                } else {
                    at += 1;
                }
            }
            prefix.truncate(depth);
            return at + 1;
        }
        if !is_name(tokens, at) && text(tokens, at) != "*" {
            break;
        }
        prefix.push(text(tokens, at).to_owned());
        at += 1;
        if !separator(tokens, at) {
            break;
        }
        at += 2;
    }
    out.push(Import {
        path: prefix.clone(),
        line,
    });
    prefix.truncate(depth);
    // `use a::b as c`: the new name is no path.
    if text(tokens, at) == "as" { at + 2 } else { at }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::Source;

    const NONE: [String; 0] = [];

    fn paths(text: &str) -> Vec<String> {
        let source = Source::parse("src/x.rs", text).unwrap();
        let mut all: Vec<String> = imports(&source.tokens)
            .iter()
            .map(|i| i.path.join("::"))
            .collect();
        all.sort();
        all
    }

    #[test]
    fn groups_are_expanded() {
        assert_eq!(
            paths("use crate::{app::App, k8s::{self, Kube as K}, output};"),
            [
                "crate::app::App",
                "crate::k8s::Kube",
                "crate::k8s::self",
                "crate::output"
            ]
        );
    }

    #[test]
    fn paths_in_code_and_macros_count_and_test_code_does_not() {
        assert_eq!(
            paths("fn f() { crate::cli::gc(1); json!({ \"a\": std::fs::read(p) }) }"),
            ["crate::cli::gc", "std::fs::read"]
        );
        assert_eq!(
            paths("#[cfg(test)] mod tests { use crate::app::App; }"),
            NONE
        );
    }

    #[test]
    fn heads_and_tails() {
        let import = Import {
            path: ["std", "process", "Command", "new"]
                .map(str::to_owned)
                .to_vec(),
            line: 1,
        };
        assert!(import.ends_with("Command::new") && import.starts_with("std::process"));
        assert!(!import.ends_with("new::x") && !import.starts_with("std::proc"));
    }
}
