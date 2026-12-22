//! What is left when a step of a grant does not go through: an end that could not undo everything,
//! an approval whose issue failed, and access that is added to a running job.

mod support;

use serde_json::Value;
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
