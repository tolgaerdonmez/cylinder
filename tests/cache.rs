//! token-cache: shared, locked, atomic cache; single-use refresh under concurrency; disposal
//! claimed once.

mod support;

use std::io::Write as _;

use support::{Env, show};

fn id(v: &serde_json::Value) -> String {
    v["grant"].as_str().unwrap().to_owned()
}

fn get_many(env: &Env, grant: &str, n: usize) -> Vec<String> {
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    let children: Vec<_> = (0..n)
        .map(|_| {
            let mut c = env
                .cy_process()
                .args(["git-credential", "get", "--grant", grant])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            c.stdin
                .take()
                .unwrap()
                .write_all(format!("protocol=http\nhost={host}\npath=acme/app.git\n").as_bytes())
                .unwrap();
            c
        })
        .collect();
    children
        .into_iter()
        .map(|c| {
            let out = c.wait_with_output().unwrap();
            assert!(out.status.success(), "{}", show(&out));
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .find_map(|l| l.strip_prefix("password=").map(str::to_owned))
                .unwrap_or_default()
        })
        .collect()
}

#[test]
fn twenty_parallel_gets_at_the_expiry_edge_mint_once() {
    let env = Env::app_bot();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let first = get_many(&env, &g, 1);
    assert_eq!(env.fake.state().mints, 1);
    let cache = env.state.join("tokens").join(&g).join("acme.json");
    let mut entry: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    entry["expires_at"] = (jiff::Timestamp::now().as_millisecond() + 60_000).into();
    std::fs::write(&cache, entry.to_string()).unwrap();
    let tokens = get_many(&env, &g, 20);
    assert_eq!(env.fake.state().mints, 2, "exactly one mint for the 20");
    assert!(
        tokens
            .iter()
            .all(|t| t == &tokens[0] && t.starts_with("ghs_")),
        "{tokens:?}"
    );
    assert_ne!(tokens[0], first[0]);
    assert!(
        env.fake.state().tokens.contains_key(&tokens[0]),
        "complete, valid token"
    );
}

#[test]
fn parallel_refresh_happens_once() {
    let env = Env::new();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let app = env.app();
    let store = app.rootstore();
    let mut user = store.user().unwrap().unwrap();
    let old = user.access_token.expose().to_owned();
    user.expires_at = jiff::Timestamp::now().as_millisecond() + 60_000;
    store.put_user(&user).unwrap();
    let tokens = get_many(&env, &g, 20);
    assert_eq!(env.fake.state().refreshes, 1, "one refresh request");
    assert!(
        tokens.iter().all(|t| t == &tokens[0] && t != &old),
        "{tokens:?}"
    );
    assert_eq!(
        store.user().unwrap().unwrap().access_token.expose(),
        tokens[0],
        "the rotation is what the root store holds"
    );
}

#[test]
fn parallel_gc_disposes_an_expired_grant_once() {
    let env = Env::app_bot();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    get_many(&env, &g, 1);
    let journal = cylinder::state::open_with(&env.state, &env.ws).unwrap();
    let fiber = cylinder::grant::get(&journal, &g)
        .unwrap()
        .fiber_id
        .unwrap();
    journal
        .set_expiry(&cylinder_core::Cause::new("test"), &fiber, Some(1))
        .unwrap();
    let children: Vec<_> = (0..2)
        .map(|_| {
            env.cy_process()
                .arg("gc")
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for c in children {
        let out = c.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", show(&out));
    }
    assert_eq!(env.fake.state().count("DELETE", "/installation/token"), 1);
    assert_eq!(
        journal.fiber_state(&fiber).unwrap().as_deref(),
        Some("disposed")
    );
}
