//! What a grant covers is what was decided: one spelling per repository, no repository nobody
//! decided, and no permission on a repository it was not granted for.

mod support;

use serde_json::json;
use support::{Env, show};

fn id(v: &serde_json::Value) -> String {
    v["grant"].as_str().unwrap().to_owned()
}

fn owner_policy(env: &Env, text: &str) {
    std::fs::write(env.config.join("policy.toml"), text).unwrap();
}

/// What the credential helper answers for `repo` under `grant`.
fn credential(env: &Env, grant: &str, repo: &str) -> std::process::Output {
    let host = env.fake.url.trim_start_matches("http://").to_owned();
    env.cy()
        .args(["git-credential", "get", "--grant", grant])
        .write_stdin(format!("protocol=http\nhost={host}\npath={repo}.git\n\n"))
        .output()
        .unwrap()
}

/// GitHub does not tell `acme/lib` from `acme/Lib`; the owner's rules do.
#[test]
fn an_owner_rule_holds_for_every_spelling_of_a_repository() {
    let env = Env::new();
    owner_policy(
        &env,
        "[[rule]]\ncapability = \"github:acme/lib#*\"\nverdict = \"deny\"\n",
    );
    assert_eq!(
        env.grant(&["w0", "--repo", "acme/lib"], 4)["state"],
        "denied"
    );
    let (_, v, out) = env.json(&["grant", "w1", "--repo", "acme/Lib"]);
    assert_eq!(v["state"], "denied", "{}", show(&out));
}

#[test]
fn an_owner_rule_and_a_repository_may_be_spelled_differently() {
    for rule in ["Acme/Lib", "acme/lib.git", "ACME/*"] {
        let env = Env::new();
        owner_policy(
            &env,
            &format!("[[rule]]\ncapability = \"github:{rule}#*\"\nverdict = \"deny\"\n"),
        );
        for repo in ["acme/lib", "Acme/Lib", "acme/lib.git", "acme/LIB.GIT"] {
            let (_, v, out) = env.json(&["grant", "w1", "--repo", repo]);
            assert_eq!(v["state"], "denied", "{rule} {repo}: {}", show(&out));
        }
    }
}

#[test]
fn a_repository_without_a_canonical_name_is_refused() {
    let env = Env::new();
    for repo in [
        "acme/lib/",
        "/acme/lib",
        "acme//lib",
        "acme/lib.git.git",
        "acme/.git",
        "acme/%6cib",
        "acme/l\u{131}b",
        "acme/lib#x",
        "acme/lib?x",
        "acme/..",
        "https://github.com/acme/lib",
    ] {
        let (code, v, _) = env.json(&["grant", "w1", "--repo", repo]);
        assert_eq!(
            (code, v["error"]["code"].as_str()),
            (Some(2), Some("grant.bad_repo")),
            "{repo}"
        );
    }
}

/// Two spellings are one repository: one capability each, and no second one to escalate for.
#[test]
fn two_spellings_are_one_repository() {
    let env = Env::new();
    let v = env.grant(&["w1", "--repo", "acme/app", "--repo", "Acme/App.git"], 0);
    assert_eq!(v["repos"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["capabilities"].as_array().unwrap().len(), 4, "{v}");
    assert_eq!(v["capabilities"][0], "github:acme/app#contents=write");
    let token = credential(&env, &id(&v), "ACME/app");
    assert!(String::from_utf8_lossy(&token.stdout).contains("password="));
}

/// An account in the owner's config counts whatever its case.
#[test]
fn an_account_is_known_in_any_case() {
    let env = Env::new();
    let file = env.config.join("cylinder.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("acme = 1001", "Acme = 1001")).unwrap();
    env.grant(&["w1", "--repo", "acme/app"], 0);
}

/// Requests from before names had one spelling are still found, decided and issued.
#[test]
fn a_waiting_grant_with_an_older_spelling_goes_on() {
    let env = Env::new();
    let g = id(&env.grant(&["w1", "--repo", "acme/app", "--repo", "acme/lib"], 3));
    {
        let app = env.app();
        let journal = app.journal().unwrap();
        journal
            .store()
            .write(|tx| {
                tx.conn().execute(
                    "UPDATE grants SET request = replace(request, 'acme/lib', 'acme/Lib'),
                                       partial = replace(partial, 'acme/lib', 'acme/Lib')",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
    }
    let lib = "github:acme/Lib#contents=write";
    let (_, v, out) = env.json(&["approve", &g, "--only", lib, "--reason", "only lib"]);
    assert_eq!(v["state"], "approved", "{}", show(&out));
    assert_eq!(v["repos"], json!(["acme/Lib"]));
    assert_eq!(v["mode"], "app-bot");
}

/// `--repo` may only name a repository some capability is about: nothing else is decided.
#[test]
fn every_repository_of_a_grant_was_decided() {
    let env = Env::app_bot();
    env.write_config("[profiles.docs]\ncapabilities = [\"github:acme/app#contents=write\"]\n");
    // The owner never lets anyone write to acme/lib.
    owner_policy(
        &env,
        "[[rule]]\ncapability = \"github:acme/lib#*\"\nverdict = \"deny\"\n",
    );
    let honest = env.grant(&["w0", "--repo", "acme/lib"], 4);
    assert_eq!(honest["state"], "denied");

    let (_, v, out) = env.json(&["grant", "w1", "--profile", "docs", "--repo", "acme/lib"]);
    let token = credential(&env, v["grant"].as_str().unwrap_or("g_0"), "acme/lib");
    let mints: Vec<_> = env
        .fake
        .state()
        .requests
        .iter()
        .filter(|r| r.path.ends_with("/access_tokens"))
        .map(support::fake_github::Req::json)
        .collect();
    assert!(
        !String::from_utf8_lossy(&token.stdout).contains("password="),
        "a token for a repository the owner denied: mint {mints:?}\n{}",
        show(&out)
    );
}

#[test]
fn a_repository_the_profile_does_not_ask_for_is_refused() {
    let env = Env::new();
    env.write_config(
        "[profiles.org]\ncapabilities = [\"github:acme#members=read\"]\n\
         [profiles.deploy]\ncapabilities = [\"deploy:{repo}#run\"]\n\
         [profiles.docs]\ncapabilities = [\"github:Acme/App#contents=write\"]\n",
    );
    let ask = |profile: &str, repos: &[&str]| {
        let mut args = vec!["grant", "w1", "--profile", profile];
        args.extend(repos.iter().flat_map(|r| ["--repo", r]));
        args.extend(support::EXPLAINED);
        let (code, v, _) = env.json(&args);
        (code, v["error"]["code"].as_str().map(str::to_owned))
    };
    let refused = (Some(2), Some("grant.repo_not_asked_for".to_owned()));
    // Access to the organization, or something else about the repository, is not access to it.
    assert_eq!(ask("org", &["acme/app"]), refused);
    assert_eq!(ask("deploy", &["acme/app"]), refused);
    assert_eq!(ask("docs", &["acme/app", "acme/lib"]), refused);
    assert_eq!(ask("docs", &["acme/app"]), (Some(0), None));
    assert_eq!(ask("org", &[]), (Some(0), None));
}

/// One repository is written, the other only read. An installation token has one permission set for
/// all its repositories.
#[test]
fn a_token_writes_only_where_writing_was_granted() {
    let env = Env::app_bot();
    env.write_config(
        "[profiles.mixed]\ncapabilities = [\"github:{repo}#contents=read\", \
         \"github:acme/app#contents=write\"]\n",
    );
    let v = env.grant(
        &[
            "w1",
            "--profile",
            "mixed",
            "--repo",
            "acme/app",
            "--repo",
            "acme/lib",
        ],
        0,
    );
    let token = credential(&env, &id(&v), "acme/lib");
    assert!(token.status.success(), "{}", show(&token));
    let st = env.fake.state();
    let mint = st
        .requests
        .iter()
        .find(|r| r.path.ends_with("/access_tokens"))
        .unwrap()
        .json();
    let writes_to_lib = mint["permissions"]["contents"] == "write"
        && mint["repositories"]
            .as_array()
            .is_none_or(|r| r.contains(&json!("lib")));
    assert!(!writes_to_lib, "{mint}");
}

/// Case 1 in `user` mode, the default. The token itself is wider there (documented), so the helper
/// is what holds the grant's repositories.
#[test]
fn every_repository_of_a_user_mode_grant_was_decided() {
    let env = Env::new();
    env.write_config("[profiles.docs]\ncapabilities = [\"github:acme/app#contents=write\"]\n");
    owner_policy(
        &env,
        "[[rule]]\ncapability = \"github:acme/lib#*\"\nverdict = \"deny\"\n",
    );
    let (_, v, out) = env.json(&["grant", "w1", "--profile", "docs", "--repo", "acme/lib"]);
    let token = credential(&env, v["grant"].as_str().unwrap_or("g_0"), "acme/lib");
    assert!(
        !String::from_utf8_lossy(&token.stdout).contains("password="),
        "the helper answered for a repository the owner denied\n{}",
        show(&out)
    );
}

/// The mints so far, without the account's installation id.
fn mints(env: &Env) -> Vec<serde_json::Value> {
    let st = env.fake.state();
    let minted = st
        .requests
        .iter()
        .filter(|r| r.path.ends_with("/access_tokens"));
    minted.map(support::fake_github::Req::json).collect()
}

#[test]
fn repositories_with_the_same_access_share_a_token() {
    let env = Env::app_bot();
    let args = [
        "w1",
        "--profile",
        "github-reader",
        "--repo",
        "acme/app",
        "--repo",
        "Acme/lib",
    ];
    let g = id(&env.grant(&args, 0));
    let first = credential(&env, &g, "acme/app").stdout;
    assert_eq!(credential(&env, &g, "acme/lib").stdout, first);
    let minted = mints(&env);
    assert_eq!(minted.len(), 1, "{minted:?}");
    assert_eq!(minted[0]["repositories"], json!(["app", "lib"]));
}

#[test]
fn each_repository_gets_its_own_access() {
    let env = Env::app_bot();
    env.write_config(
        "[profiles.mixed]\ncapabilities = [\"github:{repo}#contents=read\", \
         \"github:{repo}#metadata=read\", \"github:ACME/App#contents=write\"]\n",
    );
    let args = [
        "w1",
        "--profile",
        "mixed",
        "--repo",
        "acme/app",
        "--repo",
        "acme/lib",
    ];
    let g = id(&env.grant(&args, 0));
    for repo in ["acme/app", "acme/lib", "acme/APP"] {
        let out = credential(&env, &g, repo);
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("password="),
            "{}",
            show(&out)
        );
    }
    // A call that names no repository gets what holds for both.
    env.fake_bin("gh", "#!/bin/sh\nexit 0\n");
    let out = env
        .cy()
        .current_dir(env.dir.path())
        .args(["gh-shim", "--grant", &g, "--", "api", "user"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    let of = |repos: &[&str], level: &str| json!({ "repositories": repos, "permissions": { "contents": level, "metadata": "read" } });
    let expected = [
        of(&["app"], "write"),
        of(&["lib"], "read"),
        of(&["app", "lib"], "read"),
    ];
    assert_eq!(mints(&env), expected);
}

#[test]
fn access_to_one_repository_is_not_access_to_the_organization() {
    let env = Env::app_bot();
    env.write_config(
        "[profiles.mixed]\ncapabilities = [\"github:{repo}#contents=write\", \
         \"github:acme#members=read\"]\n",
    );
    let g = id(&env.grant(&["w1", "--profile", "mixed", "--repo", "acme/app"], 0));
    env.fake_bin("gh", "#!/bin/sh\nexit 0\n");
    credential(&env, &g, "acme/app");
    let out = env
        .cy()
        .args(["gh-shim", "--grant", &g, "--", "api", "orgs/Acme/members"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    let expected = [
        json!({ "repositories": ["app"], "permissions": { "contents": "write" } }),
        json!({ "permissions": { "members": "read" } }),
    ];
    assert_eq!(mints(&env), expected);
}

/// A grant issued before every repository had to be asked for: the others go on, that one does not.
#[test]
fn an_older_grant_reaches_only_what_was_decided() {
    let env = Env::app_bot();
    let g = id(&env.grant(&["w1", "--repo", "acme/app"], 0));
    let app = env.app();
    app.journal()
        .unwrap()
        .store()
        .write(|tx| {
            tx.conn().execute(
                "UPDATE grants SET request = json_set(request, '$.repos', json('[\"acme/app\",\"acme/lib\"]'))",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(!credential(&env, &g, "acme/lib").status.success());
    assert!(credential(&env, &g, "acme/app").status.success());
    assert_eq!(mints(&env).len(), 1);
    assert_eq!(mints(&env)[0]["repositories"], json!(["app"]));
}
