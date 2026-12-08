//! A test program for `cy exec` (built by `cargo test`, never installed): reads the secrets
//! from the descriptor `CYLINDER_SECRETS_FD` names and prints, as one JSON line, what it got:
//! the secrets, its whole environment, its argv and which descriptors above 3 are open.

use std::collections::BTreeMap;
use std::io::Read as _;

fn main() {
    let fd = std::env::var("CYLINDER_SECRETS_FD").unwrap_or_default();
    let source = if fd == "0" { "/dev/stdin" } else { "/dev/fd/3" };
    let mut text = String::new();
    let read = std::fs::File::open(source)
        .and_then(|mut f| f.read_to_string(&mut text))
        .is_ok();
    let secrets: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let argv: Vec<String> = std::env::args().collect();
    let open: Vec<u32> = (4..=32)
        .filter(|n| std::fs::metadata(format!("/dev/fd/{n}")).is_ok())
        .collect();
    println!(
        "{}",
        serde_json::json!({
            "read": read,
            "secrets": secrets,
            "env": env,
            "argv": argv,
            "open_fds": open,
        })
    );
}
