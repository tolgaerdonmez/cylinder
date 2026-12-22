//! secret-delivery: `cy run` hands a grant's secret keys to its command as `0400` files or named
//! variables, removes them when the command exits, and never lets a value reach any other
//! channel. Uses the real sops and a local git origin; the box has no GitHub App.

mod secret_fixture;

use std::path::{Path, PathBuf};

use secret_fixture::Env;
use serde_json::Value;

/// Delivered as a file.
const FILE_VALUE: &str = "AGE-SECRET-KEY-PLANTEDfileVALUE0123456789";
/// Delivered as `OPENAI_API_KEY`.
const VAR_VALUE: &str = "sk-PLANTEDvarVALUE0123456789abcdef";
/// In the same file but never granted.
const OTHER_VALUE: &str = "PLANTEDnotGRANTEDvalue0123456789";
const PLANTED: [&str; 4] = [FILE_VALUE, VAR_VALUE, OTHER_VALUE, secret_fixture::PLANTED];

const DEPLOY: &str = "\n[profiles.deploy]\ncapabilities = [\
                      \"secret:acme/app/agent/age-key#read\", \
                      \"secret:acme/app/agent/openai#read\"]\n\
                      secret_env = { OPENAI_API_KEY = \"acme/app/agent/openai\" }\n";

struct Box {
    env: Env,
    /// The workspace root (on tmpfs when this system has `/dev/shm`).
    ws: tempfile::TempDir,
    /// Where the jobs write what they saw.
    results: tempfile::TempDir,
}

/// The `agent` file (keys `age-key`, `openai`, `other`) published for this box, and the owner
/// config with this box's name, an identity and `profiles`.
fn setup(profiles: &str) -> Box {
    let env = Env::new();
    env.owner(
        &[
            "box",
            "add",
            "mac",
            "--recipient",
            &env.mac,
            "--file",
            "agent",
        ],
        None,
    );
    env.set("agent", "age-key", FILE_VALUE);
    env.set("agent", "openai", VAR_VALUE);
    env.set("agent", "other", OTHER_VALUE);
    env.publish("add agent secrets");
    env.configure_top(
        "box = \"mac\"\n",
        &format!("\n[identity]\nname = \"Ada\"\nemail = \"ada@example.com\"\n{profiles}"),
    );
    let shm = Path::new("/dev/shm");
    let ws = if shm.is_dir() {
        tempfile::tempdir_in(shm).unwrap()
    } else {
        tempfile::tempdir().unwrap()
    };
    Box {
        env,
        ws,
        results: tempfile::tempdir().unwrap(),
    }
}

impl Box {
    /// `cy args` with this box's workspace root; returns (code, stdout, stderr) after checking
    /// that no planted value is in either output.
    fn cy(&self, args: &[&str]) -> (i32, String, String) {
        let out = self
            .env
            .cy()
            .env("CYLINDER_WORKSPACE_DIR", self.ws.path())
            .env("RESULTS", self.results.path())
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        for value in PLANTED {
            assert!(
                !stdout.contains(value) && !stderr.contains(value),
                "`cy {args:?}` printed a secret:\n{stdout}\n{stderr}"
            );
        }
        (out.status.code().unwrap_or(-1), stdout, stderr)
    }

    fn grant(&self, profile: &str, expect: i32) -> Value {
        let (code, out, err) = self.cy(&[
            "grant",
            "deploy-job",
            "--profile",
            profile,
            "--what",
            "Deploy the app",
            "--why",
            "The release is due",
            "--json",
        ]);
        assert_eq!(code, expect, "{out}\n{err}");
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}\n{err}"))
    }

    fn result(&self, name: &str) -> String {
        std::fs::read_to_string(self.results.path().join(name)).unwrap_or_default()
    }

    fn audit(&self) -> Vec<(String, String, Value)> {
        let journal = cylinder::state::open(&self.env.project.state()).unwrap();
        cylinder_core::audit::records(journal.store())
            .unwrap()
            .into_iter()
            .map(|r| (r.action, r.subject, serde_json::from_str(&r.data).unwrap()))
            .collect()
    }
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            files(&path, out);
        } else if kind.is_file() {
            out.push(path);
        }
    }
}

/// No file under `dirs` holds a planted value.
fn assert_nowhere(dirs: &[&Path]) {
    let mut all = Vec::new();
    for dir in dirs {
        files(dir, &mut all);
    }
    assert_ne!(all.len(), 0, "nothing to search");
    for path in all {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        for value in PLANTED {
            assert!(
                !text.contains(value),
                "{} holds a planted secret",
                path.display()
            );
        }
    }
}

const JOB: &str = r#"set -e
printf '%s' "$CYLINDER_SECRETS_DIR" > "$RESULTS/dir"
cat "$CYLINDER_SECRETS_DIR/acme/app/agent/age-key" > "$RESULTS/file"
printf '%s' "$OPENAI_API_KEY" > "$RESULTS/var"
ls -R "$CYLINDER_SECRETS_DIR" > "$RESULTS/ls"
ls -l "$CYLINDER_SECRETS_DIR/acme/app/agent/age-key" | cut -c1-10 > "$RESULTS/file-mode"
ls -ld "$CYLINDER_SECRETS_DIR" | cut -c1-10 > "$RESULTS/dir-mode"
cat "$CYLINDER_WORKSPACE/env" > "$RESULTS/workspace-env"
exit 7
"#;

#[test]
fn planted_secrets_reach_the_job_and_nowhere_else() {
    let b = setup(DEPLOY);
    // Secrets only, no repository: no GitHub App is needed, and `agent` files are `auto`.
    let v = b.grant("deploy", 0);
    assert_eq!(v["state"], "active", "{v}");
    assert_eq!(v["verdict"], "auto", "{v}");
    let g = v["grant"].as_str().unwrap().to_owned();
    let (code, out, err) = b.cy(&["run", "--grant", &g, "--", "sh", "-c", JOB]);
    assert_eq!(code, 7, "the command's status passes through\n{out}\n{err}");
    // The job saw both values, each through its own channel.
    assert_eq!(b.result("file"), FILE_VALUE);
    assert_eq!(b.result("var"), VAR_VALUE);
    let listing = b.result("ls");
    assert!(listing.contains("age-key"), "{listing}");
    assert!(
        !listing.contains("openai"),
        "a variable key is not also a file: {listing}"
    );
    assert!(!listing.contains("other"), "{listing}");
    assert_eq!(b.result("file-mode").trim(), "-r--------");
    assert_eq!(b.result("dir-mode").trim(), "drwx------");
    let dir = PathBuf::from(b.result("dir"));
    assert_eq!(dir, b.ws.path().join(&g).join("secrets"));
    assert!(!dir.exists(), "removed when the command exits");
    assert!(
        b.ws.path().join(&g).join("env").exists(),
        "the grant is still active"
    );
    // Audit names the keys and how they went, never a value.
    let audit = b.audit();
    let (_, subject, data) = audit
        .iter()
        .find(|(a, _, _)| a == "grant.secrets.delivered")
        .expect("delivery audited");
    assert_eq!(subject, &g);
    let keys = data["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 2, "{data}");
    assert!(
        keys.iter()
            .any(|k| k["key"] == "acme/app/agent/age-key" && k["as"] == "file")
    );
    assert!(
        keys.iter()
            .any(|k| k["key"] == "acme/app/agent/openai" && k["as"] == "OPENAI_API_KEY")
    );
    // A second run delivers again from the default branch.
    let (code, _, _) = b.cy(&["run", "--grant", &g, "--", "sh", "-c", JOB]);
    assert_eq!(code, 7);
    assert_eq!(b.result("file"), FILE_VALUE);
    // A failing command, then the grant ends.
    let (code, _, _) = b.cy(&["run", "--grant", &g, "--", "sh", "-c", "exit 3"]);
    assert_eq!(code, 3);
    let (code, out, err) = b.cy(&["grant", "end", &g]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(!b.ws.path().join(&g).exists());
    // Every channel: no planted value in the state, config or workspace directories (journal and
    // audit included), the workspace env file, or any argument list the sops wrapper saw.
    assert_ne!(b.result("workspace-env"), "");
    for value in PLANTED {
        assert!(!b.result("workspace-env").contains(value));
    }
    assert_nowhere(&[&b.env.project.state(), &b.env.config_dir(), b.ws.path()]);
    let calls = b.env.sops_calls();
    assert_ne!(calls.len(), 0, "sops ran");
    for call in calls {
        for arg in call {
            for value in PLANTED {
                assert!(!arg.contains(value), "a secret in sops argv: {arg}");
            }
        }
    }
    for line in b.env.sops_envs() {
        for value in PLANTED {
            assert!(!line.contains(value), "{line}");
        }
    }
}

#[test]
fn bad_secret_env_is_refused_before_anything_is_recorded() {
    let reserved = "\n[profiles.reserved]\ncapabilities = [\"secret:acme/app/agent/openai#read\"]\n\
                    secret_env = { PATH = \"acme/app/agent/openai\" }\n\
                    [profiles.ungranted]\ncapabilities = [\"secret:acme/app/agent/openai#read\"]\n\
                    secret_env = { OTHER = \"acme/app/agent/other\" }\n";
    let b = setup(reserved);
    for (profile, why) in [("reserved", "reserved"), ("ungranted", "does not grant")] {
        let v = b.grant(profile, 2);
        assert_eq!(v["error"]["code"], "grant.bad_secret_env", "{v}");
        assert!(v["error"]["message"].as_str().unwrap().contains(why), "{v}");
    }
    let (code, out, _) = b.cy(&["grant", "list", "--json"]);
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["grants"], serde_json::json!([]), "nothing recorded");
}

#[test]
fn failed_read_starts_nothing() {
    let missing = "\n[profiles.missing]\ncapabilities = [\
                   \"secret:acme/app/agent/age-key#read\", \"secret:acme/app/agent/absent#read\"]\n";
    let b = setup(missing);
    let v = b.grant("missing", 0);
    let g = v["grant"].as_str().unwrap().to_owned();
    let (code, out, err) = b.cy(&[
        "run",
        "--grant",
        &g,
        "--",
        "sh",
        "-c",
        "touch \"$RESULTS/started\"",
    ]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("absent"), "names the key: {err}");
    assert!(!b.results.path().join("started").exists(), "not started");
    assert!(
        !b.ws.path().join(&g).join("secrets").exists(),
        "nothing written"
    );
}

#[test]
fn killed_wrapper_leaves_secrets_until_the_grant_ends() {
    let b = setup(DEPLOY);
    let g = b.grant("deploy", 0)["grant"].as_str().unwrap().to_owned();
    let secrets = b.ws.path().join(&g).join("secrets");
    let (code, _, _) = b.cy(&[
        "run",
        "--grant",
        &g,
        "--",
        "sh",
        "-c",
        "kill -9 $PPID; sleep 1",
    ]);
    assert_eq!(code, -1, "the wrapper was killed");
    assert!(
        secrets.join("acme/app/agent/age-key").exists(),
        "a killed wrapper cannot clean up"
    );
    let (code, out, err) = b.cy(&["grant", "end", &g]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(!secrets.exists(), "ending the grant removes them");
}

#[test]
fn a_stale_default_branch_warns_and_is_audited() {
    let b = setup(DEPLOY);
    let v = b.grant("deploy", 0);
    let g = v["grant"].as_str().unwrap().to_owned();
    let (code, _, err) = b.cy(&["run", "--grant", &g, "--", "true"]);
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("may be out of date"), "{err}");
    // The origin is unreachable: cy falls back to the last fetched commit of the default branch.
    let away = b.env.root().join("origin-away");
    std::fs::rename(&b.env.project.origin, &away).unwrap();
    let (code, out, err) = b.cy(&["run", "--grant", &g, "--", "sh", "-c", JOB]);
    std::fs::rename(&away, &b.env.project.origin).unwrap();
    assert_eq!(code, 7, "the run goes on\n{out}\n{err}");
    assert_eq!(b.result("file"), FILE_VALUE);
    assert!(
        err.contains("cy: warning: the secrets of acme/app come from commit"),
        "{err}"
    );
    assert!(err.contains("may be out of date"), "{err}");
    let audit = b.audit();
    let rows: Vec<&Value> = audit
        .iter()
        .filter(|(a, _, _)| a == "grant.secrets.delivered")
        .map(|(_, _, d)| d)
        .collect();
    assert_eq!(rows.len(), 2);
    for key in rows[0]["keys"].as_array().unwrap() {
        assert!(key.get("stale").is_none(), "{key}");
        assert!(key["serial"].as_u64().unwrap() > 0, "{key}");
    }
    for key in rows[1]["keys"].as_array().unwrap() {
        assert!(
            key["stale"].as_str().unwrap().contains("cannot fetch"),
            "{key}"
        );
    }
}

#[test]
fn gc_removes_secrets_a_killed_wrapper_left() {
    let b = setup(DEPLOY);
    let g = b.grant("deploy", 0)["grant"].as_str().unwrap().to_owned();
    let secrets = b.ws.path().join(&g).join("secrets");
    let (code, _, _) = b.cy(&[
        "run",
        "--grant",
        &g,
        "--",
        "sh",
        "-c",
        "kill -9 $PPID; sleep 1",
    ]);
    assert_eq!(code, -1, "the wrapper was killed");
    assert!(secrets.join("acme/app/agent/age-key").exists());

    let doctor = |b: &Box| {
        let (_, out, err) = b.cy(&["doctor", "--offline", "--json"]);
        serde_json::from_str::<Value>(&out).unwrap_or_else(|e| panic!("{e}: {out}\n{err}"))
    };
    let v = doctor(&b);
    assert_eq!(v["leftover_secrets"][0]["grant"], g.as_str(), "{v}");
    assert!(
        v["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("run `cy gc`")),
        "{v}"
    );
    let (_, text, _) = b.cy(&["doctor", "--offline"]);
    assert!(text.contains("run `cy gc` to remove them"), "{text}");
    assert!(secrets.exists(), "doctor removes nothing");

    let (code, out, err) = b.cy(&["gc", "--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["secrets"]["removed"][0]["grant"], g.as_str(), "{v}");
    assert_eq!(v["clean"], true, "{v}");
    assert!(!secrets.exists(), "gc removes them");
    assert!(b.ws.path().join(&g).exists(), "the workspace stays");
    assert_eq!(doctor(&b)["leftover_secrets"], serde_json::json!([]));

    // The grant is still live: the next run delivers its secrets again.
    let (code, out, err) = b.cy(&["run", "--grant", &g, "--", "sh", "-c", JOB]);
    assert_eq!(code, 7, "{out}{err}");
    assert_eq!(b.result("file"), FILE_VALUE);
}

#[test]
fn gc_keeps_the_secrets_of_a_live_run() {
    let b = setup(DEPLOY);
    let g = b.grant("deploy", 0)["grant"].as_str().unwrap().to_owned();
    let secrets = b.ws.path().join(&g).join("secrets");
    let gc = b.results.path().join("gc.json");
    // The job runs `cy gc` while its own run holds the secrets.
    let script = format!(
        "\"$CY\" gc --json > {}; test -e \"$CYLINDER_SECRETS_DIR/acme/app/agent/age-key\"",
        gc.display()
    );
    let out = b
        .env
        .cy()
        .env("CYLINDER_WORKSPACE_DIR", b.ws.path())
        .env("CY", env!("CARGO_BIN_EXE_cy"))
        .args(["run", "--grant", &g, "--", "sh", "-c", &script])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&gc).unwrap()).unwrap();
    assert_eq!(v["secrets"]["removed"], serde_json::json!([]), "{v}");
    assert!(!secrets.exists(), "the run removes them itself");
}

#[test]
fn a_refused_key_reaches_the_job_in_no_way() {
    let b = setup(DEPLOY);
    std::fs::write(
        b.env.config_dir().join("policy.toml"),
        "[[rule]]\ncapability = \"secret:*#read\"\nverdict = \"word\"\n",
    )
    .unwrap();
    for (allowed, file, var) in [("age-key", FILE_VALUE, ""), ("openai", "", VAR_VALUE)] {
        let g = b.grant("deploy", 3)["grant"].as_str().unwrap().to_owned();
        let only = format!("secret:acme/app/agent/{allowed}#read");
        let (code, out, err) = b.cy(&["approve", &g, "--reason", "one key", "--only", &only]);
        assert_eq!(code, 3, "{out}\n{err}");
        assert_eq!(b.cy(&["grant", "resume", &g]).0, 0);
        let job = "cat \"$CYLINDER_SECRETS_DIR/acme/app/agent/age-key\" > \"$RESULTS/file\" 2>/dev/null\n\
                   printf '%s' \"${OPENAI_API_KEY-}\" > \"$RESULTS/var\"";
        let (code, out, err) = b.cy(&["run", "--grant", &g, "--", "sh", "-c", job]);
        assert_eq!(code, 0, "{out}\n{err}");
        assert_eq!(
            (b.result("file").as_str(), b.result("var").as_str()),
            (file, var)
        );
    }
}
