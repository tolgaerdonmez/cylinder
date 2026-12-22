//! A headless box's own GitHub App (H-2, H-5, H-6): the owner's machine runs the manifest and
//! device flows and streams the result over SSH stdin into the box's root store, keeping nothing;
//! each box's key rotates on its own.
//!
//! The boxes are test roots driven by `cy-priv` (debug builds only) behind a fake `ssh`.

mod priv_support;
mod support;

use std::io::{BufRead as _, Read as _, Write as _};
use std::path::PathBuf;
use std::process::Stdio;

use priv_support::{BoxSetup, FakeSsh, PrivBox, enabled, show};
use serde_json::{Value, json};
use support::fake_github::FakeApp;
use support::{Env, Setup};

const DEV_CLIENT: &str = "Iv1devboxclient01";
const DEV_SECRET: &str = "devbox-client-secret-0123456789";

/// The owner's machine (`mac`, with its own App), a remote box `devbox` reachable over the fake
/// ssh as `devbox.lan`, and a key pair for the box's own App.
struct World {
    mac: Env,
    ssh: FakeSsh,
    dev: PrivBox,
    pass: PathBuf,
    dev_pem: String,
}

/// A line of `pem` long enough to be unmistakable.
fn marker(pem: &str) -> String {
    pem.lines().nth(2).unwrap().to_owned()
}

fn world() -> World {
    let mac = Env::with(&Setup {
        mode: "app-bot",
        ..Setup::default()
    });
    let (public, pass) = priv_support::owner_key(&mac.state, mac.dir.path());
    let ssh = FakeSsh::new();
    mac.write_config(&ssh.config());
    let dev = PrivBox::new(
        "devbox",
        &BoxSetup {
            github_url: &mac.fake.url,
            owner_key: Some(&public),
            orchestrators: None,
            extra: "",
        },
    );
    ssh.add("devbox.lan", &dev);
    let (dev_pem, dev_pub) = priv_support::rsa_pair();
    mac.fake.state().apps.push(FakeApp {
        id: 501,
        slug: "ada-devbox".to_owned(),
        client_id: DEV_CLIENT.to_owned(),
        public_pems: vec![dev_pub],
        deleted: false,
    });
    World {
        mac,
        ssh,
        dev,
        pass,
        dev_pem,
    }
}

fn get(port: u16, path: &str) -> String {
    for _ in 0..400 {
        if let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", port)) {
            s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
                .unwrap();
            let mut body = String::new();
            let _ = s.read_to_string(&mut body);
            return body;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    panic!("setup server never listened");
}

/// `cy github setup --box devbox --ssh devbox.lan` through the local page and the redirect.
fn setup_devbox(w: &World) -> Value {
    w.mac.fake.state().conversions.insert(
        "code777".to_owned(),
        json!({
            "id": 501, "slug": "ada-devbox", "client_id": DEV_CLIENT, "client_secret": DEV_SECRET,
            "pem": w.dev_pem, "html_url": format!("{}/apps/ada-devbox", w.mac.fake.url),
        }),
    );
    // `cy` picks the port itself: one that was free a moment ago may be another test's by now.
    let mut child = w
        .mac
        .cy_process()
        .args([
            "--json",
            "github",
            "setup",
            "--box",
            "devbox",
            "--ssh",
            "devbox.lan",
            "--port",
            "0",
            "--passphrase-file",
            w.pass.to_str().unwrap(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = std::io::BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    stderr.read_line(&mut line).unwrap();
    let port = line
        .split("http://127.0.0.1:")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .and_then(|port| port.parse().ok())
        .unwrap_or_else(|| panic!("no address in: {line}"));
    let page = get(port, "/");
    assert!(
        page.contains("ada-devbox"),
        "App named <owner>-<box>: {page}"
    );
    let state = page
        .split("state=")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_owned();
    let done = get(port, &format!("/callback?code=code777&state={state}"));
    assert!(done.contains("stored on box devbox"), "{done}");
    let mut out = child.wait_with_output().unwrap();
    stderr.read_to_end(&mut out.stderr).unwrap();
    assert!(out.status.success(), "{}", show(&out));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn mints_on(b: &PrivBox) -> Result<String, Value> {
    let (code, v, _) = b.json(&["grant", "w1", "--repo", "acme/app"]);
    if code != Some(0) {
        return Err(v);
    }
    let g = v["grant"].as_str().unwrap().to_owned();
    let lease = std::fs::read_to_string(b.workspaces().join(&g).join("lease")).unwrap();
    let (code, v) = b.call(&json!({ "op": "mint", "grant": g, "lease": lease, "owner": "acme" }));
    if code != 0 {
        return Err(v);
    }
    Ok(v["data"]["token"].as_str().unwrap().to_owned())
}

fn mac_mints(mac: &Env) -> bool {
    let (code, v, _) = mac.json(&["grant", "w9", "--repo", "acme/app"]);
    if code != Some(0) {
        return false;
    }
    let g = v["grant"].as_str().unwrap();
    let host = mac.fake.url.trim_start_matches("http://");
    let out = mac
        .cy()
        .args(["git-credential", "get", "--grant", g])
        .write_stdin(format!("protocol=http\nhost={host}\npath=acme/app.git\n"))
        .output()
        .unwrap();
    out.status.success() && String::from_utf8_lossy(&out.stdout).contains("password=ghs_")
}

#[test]
fn setup_over_ssh_streams_the_app_into_the_box_and_keeps_nothing_here() {
    if !enabled() {
        return;
    }
    let w = world();
    // A browser would be one of these; neither may run.
    for name in ["open", "xdg-open"] {
        w.mac.fake_bin(
            name,
            &format!(
                "#!/bin/sh\ntouch '{}/browser-{name}'\n",
                w.mac.dir.path().display()
            ),
        );
    }
    // The owner's passphrase hash goes along for strong approvals on the box.
    w.mac
        .app()
        .rootstore()
        .set_passphrase(&cylinder::redact::Secret::new("owner approval passphrase"))
        .unwrap();
    let v = setup_devbox(&w);
    assert_eq!(v["app_id"], 501);
    assert_eq!(v["host"], "devbox.lan");
    for name in ["open", "xdg-open"] {
        assert!(!w.mac.dir.path().join(format!("browser-{name}")).exists());
    }
    // The box holds its App and the owner's passphrase hash.
    let (code, s) = w.dev.call(&json!({ "op": "status" }));
    assert_eq!(code, 0, "{s}");
    assert_eq!(s["data"]["app"]["app_id"], 501);
    assert_eq!(s["data"]["app"]["box"], "devbox");
    assert_eq!(
        std::fs::read_to_string(w.dev.state().join("root/passphrase")).unwrap(),
        std::fs::read_to_string(w.mac.state.join("root/passphrase")).unwrap()
    );
    // The key passed only through ssh's stdin: not in its arguments or environment, and in no
    // file on the owner's machine.
    let key = marker(&w.dev_pem);
    assert!(!w.ssh.argv().contains(&key) && !w.ssh.env().contains(&key));
    assert!(!w.ssh.argv().contains(DEV_SECRET) && !w.ssh.env().contains(DEV_SECRET));
    for dir in [&w.mac.state, &w.mac.config, &w.mac.home] {
        assert_eq!(priv_support::any_file_contains(dir, &key), None);
        assert_eq!(priv_support::any_file_contains(dir, DEV_SECRET), None);
    }
    assert_eq!(
        priv_support::any_file_contains(w.mac.dir.path(), &key),
        None
    );
    // Only the App's public description is remembered here.
    let journal = cylinder::state::open(&w.mac.state).unwrap();
    let entry = cylinder::boxes::get(&journal, "devbox").unwrap().unwrap();
    assert_eq!(entry.host, "devbox.lan");
    assert_eq!(entry.app.unwrap().client_id, DEV_CLIENT);
    // And the box mints with its own App.
    assert!(mints_on(&w.dev).is_ok());
}

#[test]
fn login_over_ssh_leaves_the_token_on_the_box_only() {
    if !enabled() {
        return;
    }
    let w = world();
    setup_devbox(&w);
    let out = w
        .mac
        .cy()
        .args([
            "--json",
            "github",
            "login",
            "--box",
            "devbox",
            "--passphrase-file",
            w.pass.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    assert!(String::from_utf8_lossy(&out.stderr).contains("ABCD-1234"));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["login"], "dev");
    assert_eq!(v["host"], "devbox.lan", "the registered host was used");
    let stored: Value = serde_json::from_str(
        &std::fs::read_to_string(w.dev.state().join("root/user.json")).unwrap(),
    )
    .unwrap();
    let token = stored["access_token"].as_str().unwrap().to_owned();
    let refresh = stored["refresh_token"].as_str().unwrap().to_owned();
    for needle in [&token, &refresh] {
        assert_eq!(
            priv_support::any_file_contains(w.mac.dir.path(), needle),
            None
        );
        assert!(!w.ssh.argv().contains(needle.as_str()) && !w.ssh.env().contains(needle.as_str()));
        assert!(!String::from_utf8_lossy(&out.stdout).contains(needle.as_str()));
        assert!(!String::from_utf8_lossy(&out.stderr).contains(needle.as_str()));
    }
    assert_eq!(w.mac.fake.state().count("POST", "/login/device/code"), 1);
}

#[test]
fn rotating_one_box_leaves_the_others_and_deleting_one_app_stops_one_box() {
    if !enabled() {
        return;
    }
    let w = world();
    w.mac.bare_repo("acme", "app");
    setup_devbox(&w);
    assert!(mints_on(&w.dev).is_ok());
    assert!(mac_mints(&w.mac));
    // The owner makes a new key on the App's page and passes the downloaded file.
    let (new_pem, new_pub) = priv_support::rsa_pair();
    w.mac.fake.state().apps[0].public_pems.push(new_pub);
    let file = w
        .mac
        .dir
        .path()
        .join("ada-devbox.2026-10-25.private-key.pem");
    std::fs::write(&file, &new_pem).unwrap();
    let rotate = |file: &std::path::Path| {
        w.mac
            .cy()
            .args([
                "--json",
                "github",
                "rotate",
                "--box",
                "devbox",
                "--key",
                file.to_str().unwrap(),
                "--passphrase-file",
                w.pass.to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };
    let out = rotate(&file);
    assert!(out.status.success(), "{}", show(&out));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["rotated"], true);
    assert_eq!(v["key_file_removed"], true);
    assert!(
        v["delete_old_key_at"]
            .as_str()
            .unwrap()
            .ends_with("/settings/apps/ada-devbox")
    );
    assert!(!file.exists(), "the downloaded key is removed");
    let stored = std::fs::read_to_string(w.dev.state().join("root/app.json")).unwrap();
    assert!(
        stored.contains(&marker(&new_pem).replace('/', "\\/"))
            || stored.contains(&marker(&new_pem))
    );
    assert!(!stored.contains(&marker(&w.dev_pem)));
    // The owner deletes the old key: the box still mints, the other box as before.
    w.mac.fake.state().apps[0].public_pems.remove(0);
    assert!(mints_on(&w.dev).is_ok(), "{:?}", mints_on(&w.dev));
    assert!(mac_mints(&w.mac));
    // A key GitHub does not know is refused and changes nothing.
    let (stranger, _) = priv_support::rsa_pair();
    let bad = w.mac.dir.path().join("stranger.pem");
    std::fs::write(&bad, &stranger).unwrap();
    let out = rotate(&bad);
    assert_eq!(out.status.code(), Some(1), "{}", show(&out));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"]["code"], "github.rotate", "{v}");
    assert!(bad.exists(), "a refused key file is left alone");
    assert_eq!(
        std::fs::read_to_string(w.dev.state().join("root/app.json")).unwrap(),
        stored
    );
    // Deleting the box's App stops that box only.
    w.mac.fake.state().apps[0].deleted = true;
    assert!(mints_on(&w.dev).is_err());
    assert!(mac_mints(&w.mac));
}

#[test]
fn local_rotation_needs_a_key_github_accepts() {
    if !enabled() {
        return;
    }
    let env = Env::app_bot();
    let (stranger, _) = priv_support::rsa_pair();
    let bad = env.dir.path().join("stranger.pem");
    std::fs::write(&bad, &stranger).unwrap();
    let before = std::fs::read_to_string(env.state.join("root/app.json")).unwrap();
    let (code, v, out) = env.json(&[
        "github",
        "rotate",
        "--box",
        "mac",
        "--key",
        bad.to_str().unwrap(),
    ]);
    assert_eq!(code, Some(1), "{}", show(&out));
    assert_eq!(v["error"]["code"], "github.rotate");
    assert_eq!(
        std::fs::read_to_string(env.state.join("root/app.json")).unwrap(),
        before
    );
    assert!(bad.exists());
}
