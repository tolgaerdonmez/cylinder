//! Names an installed plugin cannot have, because cylinder's own parts are found by them.
//!
//! A capability is recognised by its provider name and a part of cylinder by its service name. So
//! `github:` is always cylinder's own code: no plugin is called that or something one character
//! away, no kind of a plugin is, and no plugin provides a service of the host.

use cylinder_plugin_sdk::manifest::Manifest;

use super::native::catalog;

/// The providers of cylinder's own capabilities.
pub const BUILTIN_PROVIDERS: [&str; 6] =
    ["cylinder", "github", "k8s", "policy", "secret", "ssh-keys"];

/// Services the host itself provides, beside those of the built-in plugins.
const HOST_SERVICES: [&str; 9] = [
    "approvals",
    "box",
    "clock",
    "journal",
    "policy",
    "project",
    "project-source",
    "rootstore",
    "state",
];

/// Whether one inserted, deleted, changed or swapped character turns `a` into `b`.
fn one_apart(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let Some(at) = (0..short.len()).find(|&i| short[i] != long[i]) else {
        return long.len() == short.len() + 1;
    };
    if long.len() == short.len() + 1 {
        return short[at..] == long[at + 1..];
    }
    long.len() == short.len()
        && (short[at + 1..] == long[at + 1..]
            || (at + 1 < short.len()
                && short[at] == long[at + 1]
                && short[at + 1] == long[at]
                && short[at + 2..] == long[at + 2..]))
}

/// The built-in name that `name` is or looks like.
fn taken(name: &str, builtin: &[&'static str]) -> Option<String> {
    if builtin.contains(&name) {
        return Some(format!("`{name}` is the name of a built-in part"));
    }
    builtin
        .iter()
        .find(|b| one_apart(name, b))
        .map(|b| format!("`{name}` looks like the built-in `{b}`"))
}

/// Why the names in `manifest` are not the plugin's to use, if they are not.
#[must_use]
pub fn problem(manifest: &Manifest) -> Option<String> {
    let native = catalog();
    let mut builtin = BUILTIN_PROVIDERS.to_vec();
    builtin.extend(native.names());
    if let Some(why) = taken(&manifest.name, &builtin) {
        return Some(format!("the plugin name {why}"));
    }
    for kind in manifest.providers.keys() {
        if let Some(why) = taken(kind, &builtin) {
            return Some(format!("the kind {why}"));
        }
        if *kind != manifest.name && !kind.starts_with(&format!("{}-", manifest.name)) {
            return Some(format!(
                "the kind `{kind}` must be named `{name}` or start with `{name}-`",
                name = manifest.name
            ));
        }
    }
    let provided = native.provides();
    manifest
        .provides
        .iter()
        .find(|s| HOST_SERVICES.contains(&s.as_str()) || provided.contains(&s.as_str()))
        .map(|s| format!("the service `{s}` is cylinder's own, and no plugin can provide it"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(name: &str, rest: &str) -> Manifest {
        let text = format!("name = \"{name}\"\nversion = \"1\"\ncommand = [\"x\"]\n{rest}");
        Manifest::parse(&text, "cylinder-plugin.toml").unwrap()
    }

    /// The tables of a kind that can be read.
    fn kind(name: &str) -> String {
        format!(
            "[providers.{name}]\nper = \"grant\"\n[providers.{name}.access.use]\n\
             words = \"Use it\"\nreach = \"read\"\n"
        )
    }

    #[test]
    fn one_character_away() {
        for near in ["githab", "githu", "githubb", "ithub", "git-hub", "gihtub"] {
            assert!(one_apart(near, "github"), "{near}");
            assert!(one_apart("github", near), "{near}");
        }
        for far in ["github", "gitlab", "hub", "github-x", "tibhug"] {
            assert!(!one_apart(far, "github"), "{far}");
        }
    }

    #[test]
    fn built_in_names_and_look_alikes_are_refused() {
        for name in BUILTIN_PROVIDERS {
            assert!(problem(&manifest(name, "")).is_some(), "{name}");
        }
        for (name, like) in [("githab", "github"), ("secrets", "secret"), ("k9s", "k8s")] {
            let why = problem(&manifest(name, "")).unwrap();
            assert!(why.contains(&format!("`{like}`")), "{why}");
        }
        assert!(problem(&manifest("project-git", "")).is_some());
        assert_eq!(problem(&manifest("office-hours", "")), None);
        assert_eq!(problem(&manifest("tailscale", "")), None);
    }

    #[test]
    fn a_kind_carries_the_plugins_name() {
        for (name, claims, says) in [
            ("mirror", "github", "built-in part"),
            ("ssh", "ssh-keys", "built-in part"),
            ("mirror", "deploy", "start with `mirror-`"),
            ("mirror", "mirrors", "start with `mirror-`"),
        ] {
            let why = problem(&manifest(name, &kind(claims))).unwrap();
            assert!(why.contains(&format!("`{claims}`")), "{why}");
            assert!(why.contains(says), "{why}");
        }
        for own in ["mirror", "mirror-read"] {
            let m = manifest("mirror", &kind(own));
            assert_eq!(problem(&m), None, "{own}");
        }
    }

    #[test]
    fn a_service_of_the_host_is_refused() {
        for service in ["project-source", "github", "secrets", "state", "policy"] {
            let m = manifest("helper", &format!("provides = [\"{service}\"]"));
            assert!(problem(&m).unwrap().contains(service));
        }
        assert_eq!(
            problem(&manifest("helper", "provides = [\"helper\"]")),
            None
        );
    }
}
