//! What is left when a step of a grant does not go through: an end that could not undo everything,
//! an approval whose issue failed, and access that is added to a running job.

mod support;

use cylinder::grant::{Scope, approve};
use cylinder::redact::Secret;
use serde_json::{Value, json};
use support::{Env, show};

fn id(v: &Value) -> String {
    v["grant"].as_str().unwrap().to_owned()
}

/// Asks the credential helper for `acme/app` with the lease of `grant`.
fn token(env: &Env, grant: &str) -> std::process::Output {
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    env.cy()
        .args(["git-credential", "get", "--grant", grant])
        .write_stdin(format!("protocol=http\nhost={host}\npath=acme/app.git\n\n"))
        .output()
        .unwrap()
}

fn revoked(env: &Env) -> usize {
    env.fake
        .state()
        .requests
        .iter()
        .filter(|r| r.method == "DELETE" && r.path.ends_with("/installation/token"))
        .count()
}

/// Rewrites the version of the token's record, as a newer or older `cy` would have it.
fn token_version(env: &Env, version: i64) {
    let db = rusqlite::Connection::open(env.state.join("cylinder.db")).unwrap();
    let n = db
        .execute(
            "UPDATE effects SET version = ?1 WHERE kind = 'github.revoke-installation-token'",
            [version],
        )
        .unwrap();
    assert_eq!(n, 1);
}

/// The record of a token is one this `cy` does not understand, so it leaves the token alone. The
/// grant is then not over, however often one asks, and a `cy` that understands it finishes.
#[test]
fn a_grant_whose_token_was_not_revoked_is_not_reported_as_ended() {
    let env = Env::app_bot();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    assert!(token(&env, &g).status.success());
    token_version(&env, 99);
    for _ in 0..2 {
        let (code, v, out) = env.json(&["grant", "end", &g]);
        assert_ne!(code, Some(0), "{}", show(&out));
        assert_eq!(v["error"]["code"], "grant.end_incomplete", "{}", show(&out));
    }
    let (_, v, _) = env.json(&["grant", "show", &g]);
    assert!(v["state"] != "ended" && v["state"] != "expired", "{v}");
    assert!(
        !token(&env, &g).status.success(),
        "nothing new is given out"
    );
    assert_eq!(revoked(&env), 0);
    let db = rusqlite::Connection::open(env.state.join("cylinder.db")).unwrap();
    let audited: i64 = db
        .query_row(
            "SELECT count(*) FROM audit WHERE action = 'journal.refused'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(audited, 1, "said once, not by every command");
    drop(db);
    token_version(&env, 1);
    let (_, v, out) = env.json(&["grant", "end", &g]);
    assert!(
        matches!(v["state"].as_str(), Some("ended" | "expired")),
        "{}",
        show(&out)
    );
    assert_eq!(revoked(&env), 1);
}

const WORD: &str = "[[rule]]\ncapability = \"github:*#*\"\nverdict = \"word\"\n";

fn said(args: &[&'static str]) -> Vec<&'static str> {
    let mut all = args.to_vec();
    all.extend(["--what", "Change a workflow", "--why", "The build needs it"]);
    all
}

/// Issuing fails once: the App's installation is not visible. Nothing was given out.
#[test]
fn an_approval_survives_an_error_while_issuing() {
    let env = Env::new();
    std::fs::write(env.config.join("policy.toml"), WORD).unwrap();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 3));
    env.json(&["approve", &g, "--reason", "fine"]);
    let installations = std::mem::take(&mut env.fake.state().installations);
    let (code, v, out) = env.json(&["grant", "resume", &g]);
    assert_ne!(code, Some(0));
    let hint = v["error"]["hint"].as_str().unwrap();
    assert!(
        hint.contains(&format!("cy grant resume {g}")),
        "{}",
        show(&out)
    );
    let (_, v, _) = env.json(&["grant", "show", &g]);
    assert_eq!(v["state"], "approved");
    assert!(v["error"].is_string(), "{v}");
    env.fake.state().installations = installations;
    let (code, v, out) = env.json(&["grant", "resume", &g]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["state"], "active");
    assert!(v["error"].is_null(), "{v}");
}

/// The approval is good until its deadline and no longer, and only when someone gave it.
#[test]
fn a_failed_issue_does_not_prolong_anything() {
    let env = Env::new();
    std::fs::write(env.config.join("policy.toml"), WORD).unwrap();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 3));
    env.json(&["approve", &g, "--reason", "fine"]);
    let installations = std::mem::take(&mut env.fake.state().installations);
    env.json(&["grant", "resume", &g]);
    let db = rusqlite::Connection::open(env.state.join("cylinder.db")).unwrap();
    db.execute("UPDATE grants SET approved_until = 1 WHERE id = ?1", [&g])
        .unwrap();
    env.fake.state().installations = installations.clone();
    let (_, v, _) = env.json(&["grant", "resume", &g]);
    assert_eq!(v["error"]["code"], "grant.expired", "{v}");
    std::fs::remove_file(env.config.join("policy.toml")).unwrap();
    env.fake.state().installations.clear();
    let (code, _, _) = env.json(&["grant", "auto", "--repo", "acme/app"]);
    assert_ne!(code, Some(0));
    let state: String = db
        .query_row("SELECT state FROM grants WHERE subject = 'auto'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(state, "failed", "policy gives it again at once");
}

/// What a job asked for with `profile` on `acme/app`, approved until the job ends and issued.
fn extension(env: &Env, parent: &str, profile: &'static str) -> String {
    let out = env
        .cy()
        .env("CYLINDER_GRANT", parent)
        .args(["--json", "grant"])
        .args(said(&["w1", "--profile", profile, "--repo", "acme/app"]))
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["state"], "pending", "{}", show(&out));
    let child = id(&v);
    let app = env.app();
    let owner = Secret::new("correct horse battery");
    app.rootstore().set_passphrase(&owner).unwrap();
    let factor = approve::passphrase_factor(&app, &owner).unwrap();
    let evidence = approve::Evidence::Factor(factor);
    approve::approve_with(&app, &child, &evidence, Some(Scope::Job).into()).unwrap();
    let (_, v, out) = env.json(&["grant", "resume", &child]);
    assert_eq!(v["state"], "active", "{}", show(&out));
    child
}

/// The token the job uses for `acme/app` now, and the permissions of the last one minted.
fn serves(env: &Env, parent: &str) -> (Value, String) {
    let out = token(env, parent);
    assert!(out.status.success(), "{}", show(&out));
    let state = env.fake.state();
    let mint = state
        .requests
        .iter()
        .rfind(|r| r.path.ends_with("/access_tokens"));
    let answer = String::from_utf8(out.stdout).unwrap();
    (mint.unwrap().json()["permissions"].clone(), answer)
}

/// A job that may push gets more on the same repository, twice: every time it keeps what it had,
/// and what ends goes away at once, also from the token in use.
#[test]
fn more_access_takes_nothing_away() {
    let env = Env::app_bot();
    env.write_config(
        "[profiles.wf]\ncapabilities = [\"github:{repo}#workflows=write\"]\n\
         [profiles.rel]\ncapabilities = [\"github:{repo}#deployments=write\"]\n",
    );
    env.fake.state().app_permissions["deployments"] = json!("write");
    let parent = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let (own, first_token) = serves(&env, &parent);
    assert_eq!(own["contents"], "write");
    let with = |more: &[&str]| {
        let mut all = own.clone();
        for name in more {
            all[*name] = json!("write");
        }
        all
    };
    let first = extension(&env, &parent, "wf");
    assert_eq!(serves(&env, &parent).0, with(&["workflows"]));
    let second = extension(&env, &parent, "rel");
    let (both, token) = serves(&env, &parent);
    assert_eq!(both, with(&["workflows", "deployments"]));
    assert_eq!(serves(&env, &parent).1, token, "the token is kept");
    let before = revoked(&env);
    env.json(&["grant", "end", &first]);
    assert!(
        revoked(&env) >= before + 2,
        "its own token and the shared one"
    );
    assert_eq!(serves(&env, &parent).0, with(&["deployments"]));
    env.json(&["grant", "end", &second]);
    assert_eq!(serves(&env, &parent).1, first_token, "its own token again");
}

/// Wrong passphrases leave a trace and slow the next try down; the right one still counts.
#[test]
fn wrong_passphrases_are_audited_and_do_not_lock_the_owner_out() {
    let env = Env::new();
    let app = env.app();
    app.rootstore()
        .set_passphrase(&Secret::new("correct horse battery"))
        .unwrap();
    let start = std::time::Instant::now();
    for _ in 0..4 {
        let wrong = approve::passphrase_factor(&app, &Secret::new("summer26"));
        assert_eq!(wrong.unwrap_err().code, "approval.wrong_passphrase");
    }
    assert!(
        start.elapsed().as_millis() >= 1000,
        "the fourth had to wait"
    );
    approve::passphrase_factor(&app, &Secret::new("correct horse battery")).unwrap();
    let db = rusqlite::Connection::open(env.state.join("cylinder.db")).unwrap();
    let audited: Vec<String> = db
        .prepare("SELECT data FROM audit WHERE action = 'approval.passphrase.wrong' ORDER BY seq")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(audited.len(), 4);
    assert!(audited[3].contains("\"in_a_row\":4"), "{audited:?}");
    assert!(!audited.concat().contains("summer26"));
}
