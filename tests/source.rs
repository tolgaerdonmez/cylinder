//! Source checks: nothing owner-specific is hard-coded (G-1) and cleanup has no timer or
//! polling loop (L-7).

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

#[test]
fn no_owner_specific_names_in_the_source() {
    let mut files = Vec::new();
    sources(&root().join("src"), &mut files);
    sources(&root().join("crates"), &mut files);
    for (path, text) in files {
        let lower = text.to_lowercase();
        for name in [
            "owner-name",
        ] {
            assert!(!lower.contains(name), "{path} mentions `{name}`");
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
