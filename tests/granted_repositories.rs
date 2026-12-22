//! What a grant covers is what was decided: one spelling per repository, no repository nobody
//! decided, and no permission on a repository it was not granted for.

mod support;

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
    assert_eq!(v["repos"], serde_json::json!(["acme/Lib"]));
    assert_eq!(v["mode"], "app-bot");
}
