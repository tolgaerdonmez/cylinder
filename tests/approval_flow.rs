//! The whole way: the `cy` program, a real hub in this process and a device with software keys.
//! The owner key is sealed with a passphrase, so nothing asks for a Keychain or Touch ID.

mod support;

use std::fmt::Write as _;
use std::io::Read as _;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use cylinder_approval::soft::P256Key;
use cylinder_approval::{Decision, Platform, Presence, Signed, Signer as _, Verb};
use cylinder_hub::dev::device::DevDevice;
use cylinder_hub::serve::{Local, Options, Running, start};
use serde_json::{Value, json};
use support::{EXPLAINED, Env, Setup, show};
use tokio::io::{AsyncBufReadExt as _, BufReader};

const PASSPHRASE: &str = "correct horse battery staple";

struct Flow {
    env: Env,
    hub: Option<Running>,
    addr: SocketAddr,
    pass: PathBuf,
}

impl Flow {
    /// A box with approvals on, and its hub. With `local`, the hub starts the box's sync.
    async fn new(local: bool) -> Self {
        Self::holding(local, "").await
    }

    /// [`Flow::new`] with `[grants] hold`; `""` for the time a box has by default.
    async fn holding(local: bool, hold: &str) -> Self {
        let mut extra_config =
            "[profiles.deployer]\ncapabilities = [\"k8s:web#deploy\"]\n".to_owned();
        if !hold.is_empty() {
            let _ = writeln!(extra_config, "[grants]\nhold = \"{hold}\"");
        }
        let env = Env::with(&Setup {
            extra_config,
            ..Setup::default()
        });
        let secret = cylinder::secrets::Value::new(PASSPHRASE.to_owned());
        cylinder::secrets::identity::create_owner_key(&env.state, &secret).unwrap();
        let pass = env.dir.path().join("pass");
        std::fs::write(&pass, PASSPHRASE).unwrap();
        std::fs::set_permissions(&pass, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut flow = Self {
            env,
            hub: None,
            addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            pass,
        };
        flow.start_hub(local).await;
        let url = format!("http://{}", flow.addr);
        let pass = flow.pass.to_str().unwrap().to_owned();
        let (code, v, out) = flow
            .cy(&[
                "approvals",
                "init",
                "--hub-url",
                &url,
                "--passphrase-file",
                &pass,
            ])
            .await;
        assert_eq!(code, Some(0), "{}", show(&out));
        assert!(v["note"].is_null(), "{v}");
        flow
    }

    async fn start_hub(&mut self, local: bool) {
        let mut options = Options::new(&self.env.dir.path().join("hub"));
        options.listen = Some(self.addr);
        if local {
            options.local = Some(Local {
                name: "mac".to_owned(),
                program: self.local_cy(),
            });
        }
        let hub = start(options).await.unwrap();
        self.addr = hub.addr.unwrap();
        self.hub = Some(hub);
    }

    /// `cy` with this box's environment, as a program the hub can start.
    fn local_cy(&self) -> PathBuf {
        let mut script = "#!/bin/sh\nexec env -i".to_owned();
        for (key, value) in self.env.cy_process().get_envs() {
            if let Some(value) = value {
                let pair = format!("{}={}", key.display(), value.display());
                let _ = write!(script, " '{}'", pair.replace('\'', "'\\''"));
            }
        }
        let cy = assert_cmd::cargo::cargo_bin("cy");
        let _ = writeln!(script, " '{}' \"$@\"", cy.display());
        self.env.fake_bin("local-cy", &script)
    }

    fn command(&self, args: &[&str]) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::from(self.env.cy_process());
        cmd.arg("--json")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }

    /// Runs `cy --json` without holding up the hub in this process.
    async fn cy(&self, args: &[&str]) -> (Option<i32>, Value, std::process::Output) {
        parsed(self.command(args).output().await.unwrap())
    }

    async fn ask(&self, profile: &str, repos: &[&str]) -> (String, String) {
        let mut args = vec!["grant", "w1", "--profile", profile];
        for repo in repos {
            args.extend(["--repo", repo]);
        }
        args.extend(EXPLAINED);
        let (code, v, out) = self.cy(&args).await;
        assert_eq!(code, Some(3), "{}", show(&out));
        (text(&v, "grant"), text(&v, "request"))
    }

    /// Pairs a device through `cy device pair --json`.
    async fn pair(&self) -> DevDevice {
        let args = [
            "device",
            "pair",
            "--passphrase-file",
            self.pass.to_str().unwrap(),
        ];
        let mut child = self.command(&args).stdin(Stdio::piped()).spawn().unwrap();
        let _stdin = child.stdin.take();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut next = async || -> Value {
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
        };
        let offer = next().await;
        assert_eq!(offer["step"], "offer");
        let dir = self.env.dir.path().join("device");
        std::fs::create_dir_all(&dir).unwrap();
        let link = text(&offer, "link");
        let (mut device, offer, words) =
            DevDevice::claim(&dir, &link, "phone", Platform::Ios, Presence::Biometry)
                .await
                .unwrap();
        let claimed = next().await;
        assert_eq!(claimed["step"], "claimed");
        assert_eq!(claimed["words"], json!([]), "they are on the device only");
        assert_eq!(words.len(), 6);
        assert_eq!(claimed["device_id"], device.id().as_str());
        let confirmed = next().await;
        assert_eq!(confirmed["step"], "confirmed", "{confirmed}");
        let roster = device.confirmed(&offer).await.unwrap();
        assert_eq!(confirmed["roster_version"], roster.version);
        assert!(child.wait().await.unwrap().success());
        device
    }

    async fn state(&self, grant: &str) -> String {
        text(&self.cy(&["grant", "show", grant]).await.1, "state")
    }

    /// How often the audit log has `action` for `grant`.
    fn audited(&self, action: &str, grant: &str) -> usize {
        let of = |r: &&Value| r["action"] == action && r["subject"] == grant;
        self.env.audit().iter().filter(of).count()
    }
}

fn parsed(out: std::process::Output) -> (Option<i32>, Value, std::process::Output) {
    let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code(), v, out)
}

/// Waits until the hub shows a request the way `ready` wants it.
async fn seen(device: &DevDevice, request: &str, ready: impl Fn(&Value) -> bool) -> Value {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let row = device
            .get(&format!("/v1/requests/{request}"))
            .await
            .unwrap();
        if ready(&row) {
            return row;
        }
        assert!(Instant::now() < until, "{row}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn is_held(row: &Value) -> bool {
    row["state"] == "submitted" && row["resolution"]["held"]["left_ms"].is_i64()
}

fn text(v: &Value, key: &str) -> String {
    v[key]
        .as_str()
        .unwrap_or_else(|| panic!("no {key} in {v}"))
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_returns_the_issued_grant() {
    let flow = Flow::new(false).await;
    let device = flow.pair().await;
    let (grant, request) = flow.ask("deployer", &[]).await;
    let waiting = flow
        .command(&["grant", "wait", &grant, "--timeout", "60s"])
        .spawn()
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let answer = device.decide(&request, Verb::Approve, None).await.unwrap();
    assert_eq!(answer.status, 200, "{}", answer.text);
    let (code, v, out) = parsed(waiting.wait_with_output().await.unwrap());
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["state"], "active");
    assert_eq!(v["decided_by"], "device");
    assert_eq!(v["device"], device.id().as_str());
    assert!(v["workspace"].is_string());
    // The hub knows the outcome and the live grant.
    let seen = device
        .get(&format!("/v1/requests/{request}"))
        .await
        .unwrap();
    assert_eq!(seen["state"], "approved");
    assert_eq!(seen["resolution"]["confirmed_by_box"], true);
    let live = device
        .get(&format!("/v1/grants/mac/{grant}"))
        .await
        .unwrap();
    assert_eq!(live["state"], "active");
    assert_eq!(live["tier"], "strong");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denial_ends_the_wait_with_the_note() {
    let flow = Flow::new(false).await;
    let device = flow.pair().await;
    let (grant, request) = flow.ask("deployer", &[]).await;
    let waiting = flow
        .command(&["grant", "wait", &grant, "--timeout", "60s"])
        .spawn()
        .unwrap();
    let note = Some("use the reader profile");
    device.decide(&request, Verb::Deny, note).await.unwrap();
    let (code, v, out) = parsed(waiting.wait_with_output().await.unwrap());
    assert_eq!(code, Some(4), "{}", show(&out));
    assert_eq!(v["note"], "use the reader profile");
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_notices_a_local_approval_without_a_hub() {
    let mut flow = Flow::new(false).await;
    flow.hub = None;
    let (grant, _) = flow.ask("github-worker", &["acme/app", "acme/lib"]).await;
    let waiting = flow
        .command(&["grant", "wait", &grant, "--timeout", "60s"])
        .spawn()
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let approved = flow.cy(&["approve", &grant, "--reason", "fine"]).await;
    assert_eq!(approved.0, Some(3), "{}", show(&approved.2));
    let (code, v, out) = parsed(waiting.wait_with_output().await.unwrap());
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["state"], "active");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dead_hub_does_not_block_a_grant() {
    let mut flow = Flow::new(false).await;
    let device = flow.pair().await;
    flow.hub = None;
    // Something that takes connections and never answers, in the hub's place.
    let silent = loop {
        match std::net::TcpListener::bind(flow.addr) {
            Ok(listener) => break listener,
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    };
    let started = Instant::now();
    let (grant, request) = flow.ask("deployer", &[]).await;
    let took = started.elapsed();
    assert!(took >= Duration::from_secs(2), "it did try: {took:?}");
    assert!(took < Duration::from_secs(6), "{took:?}");
    assert_eq!(flow.state(&grant).await, "pending");
    // What does not wait for the owner leaves the hub alone now.
    let started = Instant::now();
    assert_eq!(flow.cy(&["grant", "list"]).await.0, Some(0));
    assert!(started.elapsed() < Duration::from_secs(2));
    drop(silent);
    flow.start_hub(false).await;
    let (code, v, out) = flow.cy(&["approvals", "sync"]).await;
    assert_eq!(
        (code, &v["reached"]),
        (Some(0), &json!(true)),
        "{}",
        show(&out)
    );
    let seen = device
        .get(&format!("/v1/requests/{request}"))
        .await
        .unwrap();
    assert_eq!(seen["state"], "pending");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_auto_grant_shows_up_at_the_hub() {
    let flow = Flow::new(false).await;
    let device = flow.pair().await;
    let (code, v, out) = flow.cy(&["grant", "w1", "--repo", "acme/app"]).await;
    assert_eq!(code, Some(0), "{}", show(&out));
    let grant = text(&v, "grant");
    let list = device.get("/v1/grants").await.unwrap();
    assert_eq!(list["counts"]["auto"], 1);
    assert_eq!(list["grants"][0]["id"], grant.as_str());
    assert_eq!(list["grants"][0]["title"], "github-worker on acme/app");
    assert_eq!(
        list["grants"][0]["capabilities"][0]["text"],
        "Change code in acme/app"
    );
    let feed = device
        .get("/v1/activity?level=routine&limit=200")
        .await
        .unwrap();
    let items = feed["items"].as_array().unwrap();
    for action in ["grant.approved", "grant.issued"] {
        assert!(
            items
                .iter()
                .any(|i| i["action"] == action && i["grant"] == grant.as_str()),
            "{action}: {feed}"
        );
    }
    assert!(
        items.iter().all(|i| i["action"] != "box.audit_gap"),
        "{feed}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forged_decision_from_the_hub_is_refused() {
    let flow = Flow::new(false).await;
    let device = flow.pair().await;
    let (grant, id) = flow.ask("deployer", &[]).await;
    let request = device.request(&id).await.unwrap();
    // A hub gone bad: it stores a decision signed by a key of its own, in the device's name.
    let key = P256Key::generate().unwrap();
    let body = Decision {
        v: 1,
        request: id.clone(),
        request_digest: request.digest(),
        box_name: "mac".to_owned(),
        decision: Verb::Approve,
        device: device.id(),
        decided_at: request.created_at,
        constraints: None,
        note: None,
    };
    let mut forged = Signed::seal(&body, &key).unwrap().signed().clone();
    let plant = |signed: &Signed| {
        let db = rusqlite::Connection::open(flow.env.dir.path().join("hub/hub.db")).unwrap();
        db.busy_timeout(Duration::from_secs(5)).unwrap();
        db.execute(
            "UPDATE requests SET state = 'submitted' WHERE id = ?1",
            [&id],
        )
        .unwrap();
        db.execute(
            "INSERT OR REPLACE INTO decisions (request, device, signed, at) VALUES (?1, ?2, ?3, 1)",
            [&id, &device.id(), &serde_json::to_string(signed).unwrap()],
        )
        .unwrap();
    };
    let mut reasons = vec!["device"];
    plant(&forged);
    let (_, v, out) = flow.cy(&["approvals", "sync"]).await;
    assert!(
        v["refused"][0].as_str().unwrap().ends_with("device"),
        "{}",
        show(&out)
    );
    // The same under the real device's key string.
    let roster = cylinder::approval::store::roster(&flow.env.app())
        .unwrap()
        .unwrap();
    forged.key = roster.devices[0].decide_key.to_string();
    assert_ne!(forged.key, key.public_key().to_string());
    plant(&forged);
    reasons.push("signature");
    flow.cy(&["approvals", "sync"]).await;
    assert_eq!(flow.state(&grant).await, "pending");
    let refused: Vec<Value> = flow
        .env
        .audit()
        .into_iter()
        .filter(|r| r["action"] == "approval.refused")
        .map(|r| r["data"]["reason"].clone())
        .collect();
    assert_eq!(refused, reasons);
    let seen = device.get(&format!("/v1/requests/{id}")).await.unwrap();
    assert_eq!(seen["state"], "pending");
    assert_eq!(seen["last_refusal"]["code"], "signature");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hub_starts_the_local_box() {
    let flow = Flow::new(true).await;
    let device = flow.pair().await;
    let (grant, request) = flow.ask("deployer", &[]).await;
    // No `cy` runs here: the hub starts it, and the answer has the outcome or says it is on its
    // way.
    device.decide(&request, Verb::Approve, None).await.unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let seen = device
            .get(&format!("/v1/requests/{request}"))
            .await
            .unwrap();
        if seen["state"] == "approved" {
            break;
        }
        assert!(Instant::now() < until, "{seen}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(flow.cy(&["grant", "resume", &grant]).await.0, Some(0));
    device.end("mac", &grant).await.unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while flow.state(&grant).await != "ended" {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_the_input_of_the_program_ends_pairing() {
    let flow = Flow::new(false).await;
    let args = [
        "device",
        "pair",
        "--passphrase-file",
        flow.pass.to_str().unwrap(),
    ];
    let mut child = flow.command(&args).stdin(Stdio::piped()).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let offer: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    let link = text(&offer, "link");
    drop(child.stdin.take());
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.code(), Some(1));
    assert_eq!(lines.next_line().await.unwrap(), None);
    let dir = tempfile::tempdir().unwrap();
    let claim = DevDevice::claim(dir.path(), &link, "x", Platform::Ios, Presence::Biometry).await;
    assert!(claim.is_err(), "the offer is closed");
}

#[test]
fn hot_paths_never_look_for_the_hub() {
    // The commands a workspace calls all the time do not mention the sync.
    for file in ["src/commands", "src/cache.rs", "src/exec.rs"] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
        let files = if path.is_dir() {
            std::fs::read_dir(path)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect()
        } else {
            vec![path]
        };
        for file in files {
            let mut text = String::new();
            std::fs::File::open(&file)
                .unwrap()
                .read_to_string(&mut text)
                .unwrap();
            for word in ["approval::sync", "sync_after", "carrier"] {
                assert!(!text.contains(word), "{}: {word}", file.display());
            }
        }
    }
}

/// Off and on again with the hub keeping its folder: neither it nor the phone is stuck.
#[tokio::test(flavor = "multi_thread")]
async fn off_and_on_again_with_the_same_hub() {
    let flow = Flow::new(false).await;
    let old = flow.pair().await;
    let (grant, request) = flow.ask("deployer", &[]).await;
    let pass = flow.pass.to_str().unwrap().to_owned();
    // A job cannot turn it off.
    let out = flow
        .command(&[
            "approvals",
            "off",
            "--remove-devices",
            "--passphrase-file",
            &pass,
        ])
        .env("CYLINDER_GRANT", "g_1")
        .output()
        .await
        .unwrap();
    let (code, v, _) = parsed(out);
    assert_eq!(
        (code, text(&v["error"], "code")),
        (Some(1), "approval.job".to_owned())
    );
    let off = ["approvals", "off", "--passphrase-file", &pass];
    let (code, v, out) = flow.cy(&off).await;
    assert_eq!(code, Some(1), "{}", show(&out));
    assert_eq!(v["error"]["code"], "approval.devices_paired");
    let (code, v, out) = flow.cy(&[&off[..], &["--remove-devices"]].concat()).await;
    assert_eq!(code, Some(0), "{}", show(&out));
    assert!(v["hub_error"].is_null(), "{v}");
    assert!(old.get("/v1/requests").await.is_err(), "the phone is out");
    assert_eq!(flow.state(&grant).await, "pending");

    let url = format!("http://{}", flow.addr);
    let init = [
        "approvals",
        "init",
        "--hub-url",
        &url,
        "--passphrase-file",
        &pass,
    ];
    let (code, v, out) = flow.cy(&init).await;
    assert_eq!(code, Some(0), "{}", show(&out));
    assert!(v["note"].is_null(), "the hub took the roster: {v}");
    std::fs::remove_dir_all(flow.env.dir.path().join("device")).unwrap();
    let phone = flow.pair().await;
    let seen = phone.get(&format!("/v1/requests/{request}")).await.unwrap();
    assert_eq!(seen["state"], "withdrawn", "{seen}");
    let (_, request) = flow.ask("deployer", &[]).await;
    let seen = phone.get(&format!("/v1/requests/{request}")).await.unwrap();
    assert_eq!(seen["state"], "pending", "{seen}");
    // The box that came back with a new key hands its log over without a gap.
    let feed = phone
        .get("/v1/activity?level=routine&limit=200")
        .await
        .unwrap();
    let items = feed["items"].as_array().unwrap();
    assert!(
        items.iter().all(|i| i["action"] != "box.audit_gap"),
        "{feed}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_answer_survives_a_new_process() {
    let mut flow = Flow::holding(false, "3s").await;
    let device = flow.pair().await;
    let (grant, request) = flow.ask("deployer", &[]).await;
    let mut syncing = {
        let answer = device.decide(&request, Verb::Approve, None);
        let sync = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            flow.command(&["approvals", "sync"]).spawn().unwrap()
        };
        let (answer, syncing) = tokio::join!(answer, sync);
        assert!(is_held(&answer.unwrap().body));
        syncing
    };
    // The process that took it dies, and the hub goes away.
    syncing.start_kill().unwrap();
    syncing.wait().await.unwrap();
    flow.hub = None;
    assert_eq!(flow.audited("approval.held", &grant), 1);
    assert_eq!(flow.audited("grant.approved", &grant), 0);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(flow.state(&grant).await, "approved");
    assert_eq!(flow.audited("grant.approved", &grant), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sync_that_took_an_answer_applies_it() {
    let flow = Flow::holding(false, "2s").await;
    let device = flow.pair().await;
    let (grant, request) = flow.ask("deployer", &[]).await;
    device.decide(&request, Verb::Approve, None).await.unwrap();
    let started = Instant::now();
    let (code, v, out) = flow.cy(&["approvals", "sync"]).await;
    let took = started.elapsed();
    assert_eq!(code, Some(0), "{}", show(&out));
    assert!(took >= Duration::from_secs(2) && took < Duration::from_secs(8));
    // It is applied and told, by this one run.
    assert_eq!(flow.audited("grant.approved", &grant), 1, "{v}");
    let row = seen(&device, &request, |_| true).await;
    assert_eq!(row["state"], "approved", "{row}");
    assert_eq!(row["resolution"]["confirmed_by_box"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_knows_nothing_of_holding_still_decides() {
    let flow = Flow::holding(false, "3s").await;
    let device = flow.pair().await;
    let (grant, request) = flow.ask("deployer", &[]).await;
    let waiting = flow
        .command(&["grant", "wait", &grant, "--timeout", "60s"])
        .spawn()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    // An app from before 1.14 posts, reads `state`, and looks again after the next event.
    let answer = device.decide(&request, Verb::Approve, None).await.unwrap();
    assert_eq!(answer.status, 200, "{}", answer.text);
    assert_eq!(answer.body["state"], "submitted");
    assert_eq!(flow.audited("grant.approved", &grant), 0);
    assert_eq!(flow.state(&grant).await, "pending");
    let (code, v, out) = parsed(waiting.wait_with_output().await.unwrap());
    assert_eq!(
        (code, &v["state"]),
        (Some(0), &json!("active")),
        "{}",
        show(&out)
    );
    let row = seen(&device, &request, |r| r["state"] == "approved").await;
    assert_eq!(row["resolution"]["confirmed_by_box"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_is_taken_back_at_the_local_box() {
    let flow = Flow::holding(true, "4s").await;
    let device = flow.pair().await;
    let (grant, request) = flow.ask("deployer", &[]).await;
    for verb in [Verb::Approve, Verb::Deny] {
        let answer = device.decide(&request, verb, None).await.unwrap();
        assert!(is_held(&answer.body), "{}", answer.text);
        let undone = device.about(&request, None).await.unwrap();
        assert_eq!(undone.body["state"], "applied", "{}", undone.text);
        let row = seen(&device, &request, |_| true).await;
        assert_eq!(row["state"], "pending", "{row}");
        assert!(row["resolution"].is_null());
    }
    tokio::time::sleep(Duration::from_millis(4500)).await;
    assert_eq!(flow.state(&grant).await, "pending");
    assert_eq!(flow.audited("approval.undone", &grant), 2);
    for final_one in ["grant.approved", "grant.denied"] {
        assert_eq!(flow.audited(final_one, &grant), 0);
    }
    let feed = device.get("/v1/activity").await.unwrap().to_string();
    assert!(feed.contains("answer taken back"), "{feed}");
    // The request is what it was: it can be answered, and that counts.
    device.decide(&request, Verb::Approve, None).await.unwrap();
    seen(&device, &request, |r| r["state"] == "approved").await;
    let late = device.about(&request, None).await.unwrap();
    assert_eq!(late.body["error"]["code"], "not_held", "{}", late.text);
    assert_eq!(flow.state(&grant).await, "approved");
}

/// Somebody who swipes through several requests: no answer waits for the hold of the one before.
#[tokio::test(flavor = "multi_thread")]
async fn answers_in_a_row_are_each_held_at_once() {
    let flow = Flow::holding(true, "8s").await;
    let device = flow.pair().await;
    let mut asked = Vec::new();
    for _ in 0..3 {
        asked.push(flow.ask("deployer", &[]).await);
    }
    for (_, request) in &asked {
        let answer = device.decide(request, Verb::Approve, None).await.unwrap();
        assert!(is_held(&answer.body), "{}", answer.text);
    }
    let undone = device.about(&asked[1].1, None).await.unwrap();
    assert_eq!(undone.body["state"], "applied", "{}", undone.text);
    for i in [0, 2] {
        seen(&device, &asked[i].1, |r| r["state"] == "approved").await;
    }
    let row = seen(&device, &asked[1].1, |_| true).await;
    assert_eq!(row["state"], "pending");
    assert_eq!(flow.state(&asked[1].0).await, "pending");
}
