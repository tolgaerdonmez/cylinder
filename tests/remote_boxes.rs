//! Remote boxes over SSH (B-1 to B-3): signed requests, `cy box add --ssh`, boxes that grant on
//! their own, and `cy box remove` reaching the box.
//!
//! The boxes are test roots driven by `cy-priv` (debug builds only) behind a fake `ssh`.

mod priv_support;
mod secret_fixture;
mod support;

use cylinder::privileged::request::Op;
use cylinder::privileged::signed::{self, Action, Receive};
use cylinder::redact::Secret;
use cylinder::rootstore::AppRecord;
use priv_support::{BoxSetup, FakeSsh, PrivBox, enabled, request, show};
use serde_json::json;

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

fn signed_call(b: &PrivBox, op: &Op) -> (i32, serde_json::Value) {
    b.call_raw(&mut b.priv_cmd(), &request(op))
}

#[test]
fn signed_requests_are_checked() {
    if !enabled() {
        return;
    }
    let owner = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    let stranger = ed25519_dalek::SigningKey::from_bytes(&[8; 32]);
    let owner_hex = cylinder::fsutil::hex(owner.verifying_key().as_bytes());
    let b = PrivBox::new(
        "devbox",
        &BoxSetup {
            github_url: "http://127.0.0.1:9",
            owner_key: Some(&owner_hex),
            orchestrators: None,
            extra: "",
        },
    );
    let op = signed::sign(&owner, "devbox", now_ms(), Action::Receive(Box::default())).unwrap();
    let (code, v) = signed_call(&b, &op);
    assert_eq!(code, 0, "{v}");
    assert!(v["data"]["recipient"].as_str().unwrap().starts_with("age1"));
    // The same request again is a replay.
    let (code, v) = signed_call(&b, &op);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (1, Some("priv.signature")),
        "{v}"
    );
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("already used")
    );
    for (op, what) in [
        (
            signed::sign(
                &stranger,
                "devbox",
                now_ms(),
                Action::Receive(Box::default()),
            )
            .unwrap(),
            "another key",
        ),
        (
            signed::sign(&owner, "nas", now_ms(), Action::Receive(Box::default())).unwrap(),
            "another box",
        ),
        (
            signed::sign(
                &owner,
                "devbox",
                now_ms() - 11 * 60_000,
                Action::Receive(Box::default()),
            )
            .unwrap(),
            "stale",
        ),
    ] {
        let (code, v) = signed_call(&b, &op);
        assert_eq!(
            (code, v["error"]["code"].as_str()),
            (1, Some("priv.signature")),
            "{what}: {v}"
        );
    }
    // Without a configured owner key nothing signed is accepted.
    let bare = PrivBox::new(
        "devbox",
        &BoxSetup {
            github_url: "http://127.0.0.1:9",
            owner_key: None,
            orchestrators: None,
            extra: "",
        },
    );
    let op = signed::sign(&owner, "devbox", now_ms(), Action::Receive(Box::default())).unwrap();
    let (code, v) = signed_call(&bare, &op);
    assert_eq!(
        (code, v["error"]["code"].as_str()),
        (1, Some("priv.no_owner_key")),
        "{v}"
    );
}

#[test]
fn box_add_over_ssh_registers_the_identity_the_box_made() {
    if !enabled() {
        return;
    }
    let mac = secret_fixture::Env::new();
    mac.set("agent", "api", "agent-value-0123456789");
    let ssh = FakeSsh::new();
    mac.configure(&ssh.config());
    let b = PrivBox::new(
        "devbox",
        &BoxSetup {
            github_url: "http://127.0.0.1:9",
            owner_key: Some(&mac.owner_key),
            orchestrators: None,
            extra: "",
        },
    );
    ssh.add("devbox.lan", &b);
    let report = mac.owner(
        &[
            "box",
            "add",
            "devbox",
            "--ssh",
            "devbox.lan",
            "--file",
            "agent",
        ],
        None,
    );
    let recipient = report["remote"]["recipient"].as_str().unwrap().to_owned();
    // The box made its identity itself, as `cylinder` (0600 in its root store).
    let key = b.state().join("root/age.key");
    assert_eq!(
        std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let identity = cylinder::secrets::identity::box_identity(&b.state(), false).unwrap();
    assert_eq!(identity.recipient(), recipient);
    assert!(mac.text(".cylinder/recipients.toml").contains(&recipient));
    let agent = mac.text(&cylinder::secrets::secret_path("agent"));
    assert!(secret_fixture::decrypts(&identity, &agent));
    // The owner's machine remembers the box.
    let journal = cylinder::state::open(&mac.project.state()).unwrap();
    let entry = cylinder::boxes::get(&journal, "devbox").unwrap().unwrap();
    assert_eq!(entry.host, "devbox.lan");
    assert_eq!(entry.recipient.as_deref(), Some(recipient.as_str()));
    assert!(ssh.argv().contains("devbox.lan"));
}

use std::os::unix::fs::PermissionsExt as _;

#[test]
fn a_box_grants_renews_and_ends_with_the_owner_machine_gone() {
    if !enabled() {
        return;
    }
    let env = support::Env::app_bot();
    env.bare_repo("acme", "app");
    let (public, _) = priv_support::owner_key(&env.state, env.dir.path());
    let b = PrivBox::new(
        "devbox",
        &BoxSetup {
            github_url: &env.fake.url,
            owner_key: Some(&public),
            orchestrators: None,
            extra: "",
        },
    );
    // The owner's machine sends the box its App once (as `cy github setup --ssh` does).
    let record = AppRecord {
        box_name: "devbox".to_owned(),
        app_id: 77,
        slug: "ada-devbox".to_owned(),
        client_id: support::CLIENT_ID.to_owned(),
        html_url: None,
        client_secret: Secret::new(support::CLIENT_SECRET),
        key_pem: Secret::new(support::private_pem()),
        stored_at: now_ms(),
    };
    let op = signed::sign(
        &priv_support::unsealed(&env.state),
        "devbox",
        now_ms(),
        Action::Receive(Box::new(Receive {
            app: Some(record),
            ..Receive::default()
        })),
    )
    .unwrap();
    let (code, v) = signed_call(&b, &op);
    assert_eq!(code, 0, "{v}");
    // Then the owner's machine is gone.
    std::fs::remove_dir_all(&env.state).unwrap();
    std::fs::remove_dir_all(&env.config).unwrap();

    let (code, v, out) = b.json(&["grant", "w1", "--repo", "acme/app"]);
    assert_eq!(code, Some(0), "{}", show(&out));
    let g = v["grant"].as_str().unwrap().to_owned();
    let work = b.root.join("home/work");
    let url = format!("{}/acme/app.git", env.fake.url);
    let out = b.git_as(&g, &["clone", "-q", &url, work.to_str().unwrap()], &b.root);
    assert!(out.status.success(), "clone: {}", show(&out));
    let mints = env.fake.state().mints;
    // Force the cached token close to expiry: the next push re-mints (renews).
    let cache = b.state().join("tokens").join(&g).join("acme.json");
    let mut entry: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cache).unwrap()).unwrap();
    entry["expires_at"] = json!(now_ms() + 60_000);
    std::fs::write(&cache, entry.to_string()).unwrap();
    std::fs::write(work.join("CHANGE"), "x\n").unwrap();
    assert!(b.git_as(&g, &["add", "CHANGE"], &work).status.success());
    assert!(
        b.git_as(&g, &["commit", "-q", "-m", "x"], &work)
            .status
            .success()
    );
    let out = b.git_as(&g, &["push", "-q", "origin", "HEAD:main"], &work);
    assert!(out.status.success(), "push: {}", show(&out));
    assert_eq!(env.fake.state().mints, mints + 1, "renewed with one mint");
    let (code, v, out) = b.json(&["grant", "end", &g]);
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["state"], "ended");
    assert!(!b.workspaces().join(&g).exists());
    assert_eq!(env.fake.state().revoked.len(), 2, "both tokens revoked");
    assert!(
        !env.state.exists(),
        "nothing went back to the owner's machine"
    );
}

fn box_with_app(
    name: &str,
    url: &str,
    owner_key: &str,
    app_id: u64,
    client_id: &str,
    pem: &str,
) -> PrivBox {
    let b = PrivBox::new(
        name,
        &BoxSetup {
            github_url: url,
            owner_key: Some(owner_key),
            orchestrators: None,
            extra: "",
        },
    );
    b.store_app(app_id, &format!("ada-{name}"), client_id, pem);
    b
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario: two boxes, a grant on each, one removal"
)]
fn removing_a_box_reaches_it_and_leaves_the_others() {
    if !enabled() {
        return;
    }
    let mac = secret_fixture::Env::new();
    mac.set("agent", "api", "agent-value-0123456789");
    let ssh = FakeSsh::new();
    mac.configure(&ssh.config());
    let (dev_pem, dev_pub) = priv_support::rsa_pair();
    let (nas_pem, nas_pub) = priv_support::rsa_pair();
    let git_root = tempfile::tempdir().unwrap();
    let fake = support::Fake::start(
        "Iv1devbox0000001",
        "devbox-client-secret",
        &dev_pub,
        git_root.path().to_path_buf(),
    );
    {
        let mut st = fake.state();
        st.main_app_id = 301;
        st.apps.push(support::fake_github::FakeApp {
            id: 302,
            slug: "ada-nas".to_owned(),
            client_id: "Iv1nas0000000001".to_owned(),
            public_pems: vec![nas_pub],
            deleted: false,
        });
        st.installations.push(support::Inst {
            id: 11,
            login: "acme".to_owned(),
            account_id: 1001,
            repos: vec!["app".to_owned()],
        });
    }
    let dev = box_with_app(
        "devbox",
        &fake.url,
        &mac.owner_key,
        301,
        "Iv1devbox0000001",
        &dev_pem,
    );
    let nas = box_with_app(
        "nas",
        &fake.url,
        &mac.owner_key,
        302,
        "Iv1nas0000000001",
        &nas_pem,
    );
    ssh.add("devbox.lan", &dev);
    ssh.add("nas.lan", &nas);
    for (name, host) in [("devbox", "devbox.lan"), ("nas", "nas.lan")] {
        mac.owner(
            &["box", "add", name, "--ssh", host, "--file", "agent"],
            None,
        );
    }
    let dev_id = cylinder::secrets::identity::box_identity(&dev.state(), false).unwrap();
    let nas_id = cylinder::secrets::identity::box_identity(&nas.state(), false).unwrap();
    let grant_on = |b: &PrivBox| {
        let (code, v, out) = b.json(&["grant", "w1", "--repo", "acme/app"]);
        assert_eq!(code, Some(0), "{}", show(&out));
        v["grant"].as_str().unwrap().to_owned()
    };
    let g_dev = grant_on(&dev);
    let g_nas = grant_on(&nas);

    let report = mac.owner(&["box", "remove", "devbox"], None);
    assert_eq!(report["remote"]["grants"]["reached"], true, "{report}");
    assert_eq!(
        report["remote"]["grants"]["ended"],
        json!([g_dev]),
        "{report}"
    );
    assert_eq!(
        report["remote"]["delete_at_github"][0]["slug"],
        "ada-devbox"
    );
    assert!(
        report["notes"]
            .to_string()
            .contains("settings/apps/ada-devbox"),
        "{report}"
    );
    assert_ne!(report["rotate"], json!([]), "{report}");
    // The recipient is gone from every file; the other box still decrypts.
    assert!(
        !mac.text(".cylinder/recipients.toml")
            .contains(dev_id.recipient())
    );
    let dir = mac.work().join(".cylinder/secrets");
    for entry in std::fs::read_dir(&dir).unwrap().flatten() {
        let text = std::fs::read_to_string(entry.path()).unwrap();
        assert!(
            !text.contains(dev_id.recipient()),
            "{}",
            entry.path().display()
        );
    }
    let agent = mac.text(&cylinder::secrets::secret_path("agent"));
    assert!(!secret_fixture::decrypts(&dev_id, &agent));
    assert!(secret_fixture::decrypts(&nas_id, &agent));
    // The removed box's grant ended there; the other box is untouched.
    let state = |b: &PrivBox, g: &str| {
        let (code, v) = b.call(&json!({ "op": "show", "grant": g }));
        assert_eq!(code, 0, "{v}");
        v["data"]["state"].as_str().unwrap().to_owned()
    };
    assert_eq!(state(&dev, &g_dev), "ended");
    assert_eq!(state(&nas, &g_nas), "active");
    let journal = cylinder::state::open(&mac.project.state()).unwrap();
    assert!(cylinder::boxes::get(&journal, "devbox").unwrap().is_none());
    assert!(cylinder::boxes::get(&journal, "nas").unwrap().is_some());
}

#[test]
fn removing_an_unreachable_box_still_removes_it_and_says_so() {
    if !enabled() {
        return;
    }
    let mac = secret_fixture::Env::new();
    mac.set("agent", "api", "agent-value-0123456789");
    let ssh = FakeSsh::new();
    mac.configure(&ssh.config());
    let b = PrivBox::new(
        "devbox",
        &BoxSetup {
            github_url: "http://127.0.0.1:9",
            owner_key: Some(&mac.owner_key),
            orchestrators: None,
            extra: "",
        },
    );
    ssh.add("devbox.lan", &b);
    mac.owner(
        &[
            "box",
            "add",
            "devbox",
            "--ssh",
            "devbox.lan",
            "--file",
            "agent",
        ],
        None,
    );
    ssh.remove("devbox.lan");
    let report = mac.owner(&["box", "remove", "devbox"], None);
    assert_eq!(report["remote"]["grants"]["reached"], false, "{report}");
    assert!(
        report["remote"]["grants"]["error"]
            .as_str()
            .unwrap()
            .contains("could not reach box"),
        "{report}"
    );
    assert!(
        report["notes"]
            .to_string()
            .contains("could not end the live grants")
    );
}

#[test]
fn enable_box_installs_the_roster() {
    if !enabled() {
        return;
    }
    let mac = secret_fixture::Env::new();
    let ssh = FakeSsh::new();
    mac.configure_top("box = \"mac\"\n", &ssh.config());
    let setup = |owner_key| BoxSetup {
        github_url: "http://127.0.0.1:9",
        owner_key: Some(owner_key),
        orchestrators: None,
        extra: "",
    };
    let b = PrivBox::new("devbox", &setup(&mac.owner_key));
    ssh.add("devbox.lan", &b);
    let enable = ["approvals", "enable-box", "devbox", "--ssh", "devbox.lan"];
    // Nothing is asked of the box before approvals are on here.
    let (code, out, err) = mac.run(&enable);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("approval.off"), "{err}");
    assert_eq!(ssh.argv(), "");

    mac.owner(
        &["approvals", "init", "--hub-url", "http://127.0.0.1:9"],
        None,
    );
    let report = mac.owner(&enable, None);
    assert_eq!(report["enforced"], true, "{report}");
    assert_eq!(report["roster_version"], 2, "{report}");
    assert!(report["note"].as_str().unwrap().contains("next sync"));
    let roster = |state: &std::path::Path| std::fs::read(state.join("roster.json")).unwrap();
    assert_eq!(roster(&b.state()), roster(&mac.project.state()));
    let owner = priv_support::unsealed(&mac.project.state());
    let signed: cylinder_approval::Signed = serde_json::from_slice(&roster(&b.state())).unwrap();
    let held = cylinder_approval::accept_roster(
        &signed,
        &cylinder_approval::Signer::public_key(&owner),
        None,
    )
    .unwrap();
    let entry = held.box_named("devbox").unwrap();
    assert!(entry.enforced);
    assert_eq!(entry.key.fingerprint(), report["key_fingerprint"]);
    assert!(!held.box_named("mac").unwrap().enforced);
    // The private half stayed on the box.
    let key = std::fs::read_to_string(b.state().join("approval.key")).unwrap();
    assert!(priv_support::any_file_contains(mac.root(), key.trim()).is_none());

    // Again changes nothing, also when the box lost its roster.
    std::fs::remove_file(b.state().join("roster.json")).unwrap();
    let report = mac.owner(&enable, None);
    assert_eq!(report["roster_version"], 2, "{report}");
    assert_eq!(roster(&b.state()), roster(&mac.project.state()));

    // A box that trusts another owner key refuses, and stays off the roster.
    let stranger = cylinder::fsutil::hex(
        ed25519_dalek::SigningKey::from_bytes(&[8; 32])
            .verifying_key()
            .as_bytes(),
    );
    let nas = PrivBox::new("nas", &setup(&stranger));
    ssh.add("nas.lan", &nas);
    let pass = mac.root().join("passphrase");
    let (code, out, err) = mac.run(&[
        "approvals",
        "enable-box",
        "nas",
        "--ssh",
        "nas.lan",
        "--passphrase-file",
        pass.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("priv.signature"), "{err}");
    assert!(!nas.state().join("approval.key").exists());
    assert_eq!(roster(&b.state()), roster(&mac.project.state()));

    // Removing the box takes it off the roster too.
    mac.owner(&["box", "add", "devbox", "--ssh", "devbox.lan"], None);
    let report = mac.owner(&["box", "remove", "devbox"], None);
    let notes = report["notes"].to_string();
    assert!(
        notes.contains("off the approvals roster (version 3)"),
        "{notes}"
    );
    let signed: cylinder_approval::Signed =
        serde_json::from_slice(&roster(&mac.project.state())).unwrap();
    let left = cylinder_approval::accept_roster(
        &signed,
        &cylinder_approval::Signer::public_key(&owner),
        None,
    )
    .unwrap();
    assert!(left.box_named("devbox").is_none() && left.box_named("mac").is_some());
}
