//! Source checks: nothing owner-specific is hard-coded (G-1) and cleanup has no timer or
//! polling loop (L-7).
//!
//! The owner-specific words are not published here: listing them would publish what the check
//! keeps out. They come from `CYLINDER_PRIVATE_WORDS` (comma-separated) or, when it is unset,
//! from the untracked file `.private-words` at the repository root (one word per line, `#`
//! starts a comment). Without either the check has nothing to look for and says so.

use std::path::Path;

fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push((
                path.display().to_string(),
                std::fs::read_to_string(&path).unwrap(),
            ));
        }
    }
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The words no source file may contain, lowercased: `CYLINDER_PRIVATE_WORDS`, else
/// `.private-words`, else none.
fn private_words() -> Vec<String> {
    let text = match std::env::var("CYLINDER_PRIVATE_WORDS") {
        Ok(list) => list.replace(',', "\n"),
        Err(_) => std::fs::read_to_string(root().join(".private-words")).unwrap_or_default(),
    };
    words_of(&text)
}

fn words_of(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| {
            l.split('#')
                .next()
                .unwrap_or_default()
                .trim()
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

#[test]
fn private_word_lists_parse() {
    assert_eq!(
        words_of("Alpha\n# comment\n  beta  # trailing\n\n"),
        ["alpha", "beta"]
    );
    assert_eq!(words_of("a,b".replace(',', "\n").as_str()), ["a", "b"]);
}

#[test]
fn no_owner_specific_names_in_the_source() {
    let words = private_words();
    if words.is_empty() {
        eprintln!(
            "no private words configured (CYLINDER_PRIVATE_WORDS or .private-words): nothing to check"
        );
        return;
    }
    let mut files = Vec::new();
    sources(&root().join("src"), &mut files);
    sources(&root().join("crates"), &mut files);
    for (path, text) in files {
        let lower = text.to_lowercase();
        for (i, word) in words.iter().enumerate() {
            // The word itself is not printed: test logs may be published.
            assert!(
                !lower.contains(word.as_str()),
                "{path} mentions private word #{} of the configured list",
                i + 1
            );
        }
    }
}

#[test]
fn cleanup_paths_have_no_timer_or_polling() {
    let mut files = Vec::new();
    for dir in ["src/grant", "src/commands"] {
        sources(&root().join(dir), &mut files);
    }
    for file in [
        "src/cache.rs",
        "src/workspace.rs",
        "src/cli.rs",
        "src/state.rs",
    ] {
        files.push((
            file.to_owned(),
            std::fs::read_to_string(root().join(file)).unwrap(),
        ));
    }
    // `cy grant wait` waits for a person's answer, which is not cleanup.
    let wait = root().join("src/grant/wait.rs").display().to_string();
    let all = files.len();
    files.retain(|(path, _)| *path != wait);
    assert_eq!(files.len(), all - 1, "exactly one file is exempt");
    for (path, text) in files {
        for pattern in [
            "sleep(",
            "interval(",
            "thread::sleep",
            "Instant::now",
            "timeout(",
        ] {
            assert!(!text.contains(pattern), "{path} contains `{pattern}`");
        }
    }
}
