//! The `deploy-box-ssh` sample, a script plugin whose access is the grant itself: installed and used
//! through `cy`, with a fake `ssh` that records its arguments.

mod plugin_support;
mod support;

use std::path::PathBuf;

use plugin_support::{repo, script};
use serde_json::json;
use support::{Env, Setup, show};

const RULES: &str = "[[rule]]\ncapability = \"cylinder:plugins/*#install\"\nverdict = \"auto\"\n\
                     [[rule]]\ncapability = \"deploy-box:*#run\"\nverdict = \"auto\"\n";

/// A box with the sample and its fake `ssh`, and the profiles `web` and `broken`.
fn world() -> (Env, PathBuf) {
    let env = Env::with(&Setup {
        extra_config: "[profiles.web]\ncapabilities = [\"deploy-box:web-1#run\"]\n\
                       [profiles.broken]\ncapabilities = [\"deploy-box:web-1#run\", \
                       \"deploy-box:fail-box#run\"]\n"
            .to_owned(),
        ..Setup::default()
    });
    script(
        &env.bin,
        "ssh",
        r#"echo "$*" >> "$(dirname "$0")/ssh.log"
if [ "$3" = "fail-box" ] && [ "$5" = "open" ]; then echo "cannot reach fail-box" >&2; exit 7; fi
if [ "$5" = "open" ]; then echo "s-123"; fi"#,
    );
    std::fs::write(env.config.join("policy.toml"), RULES).unwrap();
    let sample = repo().join("plugins/samples/deploy-box-ssh");
    let out = env
        .cy()
        .args(["plugin", "add", sample.to_str().unwrap(), "--unsigned"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    let log = env.bin.join("ssh.log");
    (env, log)
}

fn lines(log: &PathBuf) -> Vec<String> {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

#[test]
fn a_deploy_session_lives_as_long_as_the_grant() {
    let (env, log) = world();
    let v = env.grant(&["w1", "--profile", "web"], 0);
    assert_eq!(v["state"], "active", "{v}");
    assert_eq!(
        v["plugins"][0]["usage"],
        "it holds from now until the grant ends"
    );
    let id = v["grant"].as_str().unwrap();
    let opened = lines(&log);
    assert_eq!(opened.len(), 1, "{opened:?}");
    assert!(
        opened[0].starts_with("-o BatchMode=yes web-1 cy-deploy-session open "),
        "{opened:?}"
    );
    // A run changes nothing about it.
    let run = env.cy().args(["run", "--grant", id, "--", "true"]).output();
    assert!(run.unwrap().status.success());
    assert_eq!(lines(&log).len(), 1);
    assert_eq!(env.json(&["grant", "end", id]).1["ended"], json!(true));
    assert_eq!(
        lines(&log)[1..],
        ["-o BatchMode=yes web-1 cy-deploy-session close s-123"]
    );
}

#[test]
fn a_failing_script_fails_the_grant_and_what_was_opened_is_closed() {
    let (env, log) = world();
    let (code, v, out) = env.json(&["grant", "w1", "--profile", "broken"]);
    assert_eq!(code, Some(1), "{}", show(&out));
    assert_eq!(v["error"]["code"], "grant.plugin_failed");
    let said = v["error"]["message"].as_str().unwrap();
    for part in [
        "plugin deploy-box 1.0.0",
        "`deploy-box:fail-box#run`",
        "exit status 7",
        "cannot reach fail-box",
    ] {
        assert!(said.contains(part), "{said}");
    }
    // The one that failed is closed without a handle: whatever it opened for this grant.
    let calls = lines(&log);
    let has = |what: &str| calls.iter().any(|c| c.contains(what));
    assert!(has("fail-box cy-deploy-session close-all "), "{calls:?}");
    assert!(has("web-1 cy-deploy-session close s-123"), "{calls:?}");
    let grants = env.json(&["grant", "list"]).1;
    assert_eq!(grants["grants"][0]["state"], "failed");
    assert_eq!(
        env.json(&["doctor", "--offline"]).1["journal"]["failed"],
        json!([])
    );
}
