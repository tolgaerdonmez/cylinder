//! Two versions of `cy` on one database: after an update the owner can go back, and a process of
//! the older version may still run.
//!
//! Runs only when `CYLINDER_TEST_OLD_CY` names an older `cy`; otherwise it reports itself skipped.
//! Everything happens in a temporary state folder with a fake GitHub.

mod plugin_support;
mod support;

use std::path::{Path, PathBuf};
use std::process::Output;

use plugin_support::script;
use serde_json::Value;
use support::{Env, show};

struct Both<'a> {
    env: &'a Env,
    cy: &'a Path,
}

impl Both<'_> {
    fn run(&self, args: &[&str], input: &str) -> Output {
        let ours = self.env.cy_process();
        let mut cmd = std::process::Command::new(self.cy);
        cmd.env_clear();
        for (key, value) in ours.get_envs() {
            if let Some(value) = value {
                cmd.env(key, value);
            }
        }
        assert_cmd::Command::from_std(cmd)
            .args(args)
            .write_stdin(input)
            .output()
            .unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.run(&[&["--json"], args].concat(), "");
        let cy = self.cy.display();
        assert!(out.status.success(), "{cy} {args:?}: {}", show(&out));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn token(&self, grant: &str) -> String {
        let host = self.env.fake.url.trim_start_matches("http://");
        let out = self.run(
            &["git-credential", "get", "--grant", grant],
            &format!("protocol=http\nhost={host}\npath=acme/app.git\n\n"),
        );
        assert!(
            out.status.success(),
            "{}: {}",
            self.cy.display(),
            show(&out)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn grant(&self, subject: &str) -> String {
        let v = self.json(&["grant", subject, "--repo", "acme/app"]);
        assert_eq!(v["state"], "active", "{v}");
        v["grant"].as_str().unwrap().to_owned()
    }

    /// The journal and the audit chain, as this version reads them.
    fn healthy(&self) {
        let out = self.run(&["--json", "doctor", "--offline"], "");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        let journal = &v["journal"];
        for problem in ["refused", "failed", "missing_compensators"] {
            let found = journal[problem].as_array().expect("a list");
            assert_eq!(
                found,
                &Vec::<Value>::new(),
                "{}: {problem}",
                self.cy.display()
            );
        }
        assert!(
            journal["audit_records"].is_u64(),
            "the chain is whole: {journal}"
        );
        assert!(journal["audit_break"].is_null(), "{journal}");
    }
}

fn columns(env: &Env) -> Vec<String> {
    let db = rusqlite::Connection::open(env.state.join("cylinder.db")).unwrap();
    let mut stmt = db
        .prepare(
            "SELECT m.name || '.' || c.name || ' ' || c.type
             FROM sqlite_master m JOIN pragma_table_info(m.name) c
             WHERE m.type = 'table' ORDER BY 1",
        )
        .unwrap();
    let rows = stmt.query_map([], |r| r.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// Each version starts a database, and each goes on with what the other one wrote.
#[test]
fn two_versions_share_a_database() {
    let Some(old) = std::env::var_os("CYLINDER_TEST_OLD_CY").map(PathBuf::from) else {
        eprintln!("skipped: CYLINDER_TEST_OLD_CY names no older cy");
        return;
    };
    let new = assert_cmd::cargo::cargo_bin("cy");
    for (first, second) in [(&old, &new), (&new, &old)] {
        let env = Env::app_bot();
        let [a, b] = [first, second].map(|cy| Both { env: &env, cy });
        let one = a.grant("one");
        let token = a.token(&one);
        a.healthy();
        let before = columns(&env);

        assert_eq!(b.json(&["grant", "show", &one])["state"], "active");
        assert_eq!(b.token(&one), token);
        let two = b.grant("two");
        b.token(&two);
        b.healthy();
        let after = columns(&env);
        let gone: Vec<_> = before.iter().filter(|c| !after.contains(c)).collect();
        assert_eq!(gone, Vec::<&String>::new(), "a column went away");

        // Back again: each ends what the other one started.
        a.healthy();
        a.token(&two);
        assert_eq!(a.json(&["grant", "end", &two])["state"], "ended");
        assert_eq!(b.json(&["grant", "end", &one])["state"], "ended");
        for cy in [&a, &b] {
            cy.json(&["gc"]);
            cy.healthy();
            assert_eq!(cy.json(&["grant", "show", &two])["state"], "ended");
        }
        let revoked = env
            .fake
            .state()
            .requests
            .iter()
            .filter(|r| r.method == "DELETE" && r.path.ends_with("/installation/token"))
            .count();
        assert_eq!(revoked, 2, "both tokens are gone");
    }
}

/// A version that knows no kinds of plugins goes on beside one, and never calls a grant ended while
/// what a plugin handed out under it is open.
#[test]
fn an_older_version_beside_a_kind() {
    let Some(old) = std::env::var_os("CYLINDER_TEST_OLD_CY").map(PathBuf::from) else {
        eprintln!("skipped: CYLINDER_TEST_OLD_CY names no older cy");
        return;
    };
    let env = Env::new();
    let new = assert_cmd::cargo::cargo_bin("cy");
    let [old, new] = [&old, &new].map(|cy| Both { env: &env, cy });
    let dir = env.dir.path().join("tailscale");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("cylinder-plugin.toml"),
        "name = \"tailscale\"\nversion = \"1.0.0\"\nkind = \"script\"\n[providers.tailscale]\n\
         issue = \"./issue.sh\"\nrevoke = \"./revoke.sh\"\n[providers.tailscale.access.join]\n\
         words = \"Join\"\nreach = \"write\"\nvariables = [\"TS_AUTHKEY\"]\n",
    )
    .unwrap();
    let answer =
        "echo '{\"variables\":{\"TS_AUTHKEY\":\"not-a-key-1\"},\"handle\":{\"key_id\":\"k1\"}}'";
    script(&dir, "issue.sh", answer);
    script(&dir, "revoke.sh", "[ -e \"$HOME/online\" ]");
    let rule = |c: &str| format!("[[rule]]\ncapability = \"{c}\"\nverdict = \"auto\"\n");
    let rules = rule("cylinder:plugins/*#install") + &rule("tailscale:*#join");
    std::fs::write(env.config.join("policy.toml"), rules).unwrap();
    new.json(&["plugin", "add", dir.to_str().unwrap(), "--unsigned"]);
    let config = env.config.join("cylinder.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    let profile = "\n[profiles.net]\ncapabilities = [\"tailscale:ci#join\"]\n";
    std::fs::write(&config, text + profile).unwrap();

    let v = new.json(&["grant", "one", "--profile", "net"]);
    let id = v["grant"].as_str().unwrap();
    let ran = new.run(&["run", "--grant", id, "--", "true"], "");
    assert!(show(&ran).contains("was not taken back"), "{}", show(&ran));

    // The older one still grants what is its own.
    let two = old.grant("two");
    assert_eq!(old.json(&["grant", "end", &two])["state"], "ended");
    let out = old.run(&["grant", "end", id], "");
    assert!(
        show(&out).contains("grant.end_incomplete"),
        "{}",
        show(&out)
    );
    assert_ne!(old.json(&["grant", "show", id])["state"], "ended");

    // The newer one finishes it as soon as the other system answers.
    std::fs::write(env.home.join("online"), "").unwrap();
    assert_eq!(new.json(&["gc"])["not_taken_back"], serde_json::json!([]));
    let state = old.json(&["grant", "show", id])["state"].clone();
    assert!(state == "ended" || state == "expired", "{state}");
    new.healthy();
    old.healthy();
}
