//! plugin-runtime: the core crate is generic and knows no cylinder types.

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

#[test]
fn core_has_no_cylinder_types() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let deps = manifest.split("[dependencies]").nth(1).unwrap();
    let deps = deps.split("\n[").next().unwrap();
    for line in deps.lines() {
        let name = line.split('=').next().unwrap().trim();
        assert!(
            name.is_empty() || name == "cylinder-core-macros" || !name.starts_with("cylinder"),
            "cylinder-core depends on `{name}`"
        );
    }
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    for (file, text) in files {
        for word in [
            "Grant",
            "Verdict",
            "Policy",
            "GitHub",
            "Github",
            "Secret",
            "Sops",
            "cylinder::",
        ] {
            assert!(
                !text.contains(word),
                "{file} mentions `{word}`; cylinder types belong in the cylinder crate"
            );
        }
    }
}
