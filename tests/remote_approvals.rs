//! The whole way for a box with the privileged interface: the owner's machine enables it over a
//! fake `ssh`, its `cy` carries what `cy-priv` signs to a real hub in this process, and a device
//! with software keys decides. Nothing asks for a Keychain or Touch ID.

mod priv_support;
mod support;

use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use cylinder::approval::carrier::{Carrier as _, Http};
use cylinder::approval::sync::sync_call;
use cylinder::approval::{SyncOut, owner};
use cylinder_approval::{Constraints, Platform, Presence, Scope, Verb};
use cylinder_hub::dev::device::DevDevice;
use cylinder_hub::serve::{Options, Running, start};
use priv_support::{BoxSetup, FakeSsh, PrivBox, enabled};
use serde_json::{Value, json};
use support::{EXPLAINED, Env, Setup, show};
use tokio::io::{AsyncBufReadExt as _, BufReader};

const DEPLOYER: &str = "[profiles.deployer]\ncapabilities = [\"k8s:web#deploy\"]\n";

/// The owner's machine (`mac`), a remote box (`devbox`), the hub and a paired device.
struct World {
    mac: Env,
    devbox: PrivBox,
    hub: Option<Running>,
    device: DevDevice,
    _ssh: FakeSsh,
}

impl World {
    async fn new() -> Self {
        let ssh = FakeSsh::new();
        let mac = Env::with(&Setup {
            extra_config: ssh.config(),
            ..Setup::default()
        });
        let (public, pass) = priv_support::owner_key(&mac.state, mac.dir.path());
        let devbox = PrivBox::new(
            "devbox",
            &BoxSetup {
                github_url: &mac.fake.url,
                owner_key: Some(&public),
                orchestrators: None,
                extra: DEPLOYER,
            },
        );
        devbox.store_app(77, "ada-devbox", support::CLIENT_ID, support::private_pem());
        ssh.add("devbox.lan", &devbox);
        let mut options = Options::new(&mac.dir.path().join("hub"));
        options.listen = Some(([127, 0, 0, 1], 0).into());
        let hub = start(options).await.unwrap();
        let url = format!("http://{}", hub.addr.unwrap());
        as_owner(&mac, &pass, &["approvals", "init", "--hub-url", &url]).await;
        let report = as_owner(
            &mac,
            &pass,
            &["approvals", "enable-box", "devbox", "--ssh", "devbox.lan"],
        )
        .await;
        assert!(report["note"].is_null(), "{report}");
        // Paired after the box was enabled: the box gets the newer roster from the hub.
        let device = pair(&mac, &pass).await;
        Self {
            mac,
            devbox,
            hub: Some(hub),
            device,
            _ssh: ssh,
        }
    }

    /// `cy --json` on the box; with `job`, inside that grant.
    fn command(&self, job: Option<&str>, args: &[&str]) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::from(self.devbox.cy());
        cmd.arg("--json")
            .args(args)
            .envs(job.map(|g| ("CYLINDER_GRANT", g)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }

    async fn cy(&self, args: &[&str]) -> (Option<i32>, Value, Output) {
        parsed(self.command(None, args).output().await.unwrap())
    }

    /// Asks for a `strong` grant as the orchestrator: its id and its request's.
    async fn ask(&self) -> (String, String) {
        self.ask_as(None).await
    }

    /// [`World::ask`], or as the job that runs under a grant.
    async fn ask_as(&self, job: Option<&str>) -> (String, String) {
        let mut args = vec!["grant", "w1", "--profile", "deployer"];
        args.extend(EXPLAINED);
        let (code, v, out) = parsed(self.command(job, &args).output().await.unwrap());
        assert_eq!(code, Some(3), "{}", show(&out));
        (text(&v, "grant"), text(&v, "request"))
    }

    /// An active grant for a job.
    async fn job(&self, subject: &str) -> String {
        let (code, v, out) = self.cy(&["grant", subject, "--repo", "acme/app"]).await;
        assert_eq!(code, Some(0), "{}", show(&out));
        text(&v, "grant")
    }

    async fn at_hub(&self, request: &str) -> Value {
        self.device
            .get(&format!("/v1/requests/{request}"))
            .await
            .unwrap()
    }
}

async fn as_owner(mac: &Env, pass: &PathBuf, args: &[&str]) -> Value {
    let mut cmd = tokio::process::Command::from(mac.cy_process());
    cmd.arg("--json")
        .args(args)
        .arg("--passphrase-file")
        .arg(pass);
    let (code, v, out) = parsed(cmd.output().await.unwrap());
    assert_eq!(code, Some(0), "{}", show(&out));
    v
}

async fn pair(mac: &Env, pass: &PathBuf) -> DevDevice {
    let mut cmd = tokio::process::Command::from(mac.cy_process());
    let mut child = cmd
        .args(["--json", "device", "pair", "--passphrase-file"])
        .arg(pass)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let _stdin = child.stdin.take();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let offer: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    let dir = mac.dir.path().join("device");
    std::fs::create_dir_all(&dir).unwrap();
    let link = text(&offer, "link");
    let (mut device, offer, _) =
        DevDevice::claim(&dir, &link, "phone", Platform::Ios, Presence::Biometry)
            .await
            .unwrap();
    device.confirmed(&offer).await.unwrap();
    assert!(child.wait().await.unwrap().success());
    device
}

fn parsed(out: Output) -> (Option<i32>, Value, Output) {
    let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code(), v, out)
}

fn text(v: &Value, key: &str) -> String {
    v[key]
        .as_str()
        .unwrap_or_else(|| panic!("no {key} in {v}"))
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_decides_a_remote_box_and_ends_its_grant() {
    if !enabled() {
        return;
    }
    let w = World::new().await;
    let (grant, request) = w.ask().await;
    let waiting = w
        .command(None, &["grant", "wait", &grant, "--timeout", "60s"])
        .spawn()
        .unwrap();
    // The request came to the hub with the command that made it, signed by the box.
    let seen = w.device.request(&request).await.unwrap();
    assert_eq!(seen.box_name, "devbox");
    assert_eq!(
        seen.requester.observed.as_ref().unwrap().uid,
        priv_support::uid()
    );
    let answer = w
        .device
        .decide(&request, Verb::Approve, None)
        .await
        .unwrap();
    assert_eq!(answer.status, 200, "{}", answer.text);
    let (code, v, out) = parsed(waiting.wait_with_output().await.unwrap());
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(v["state"], "active");
    assert_eq!(v["decided_by"], "device");
    assert_eq!(v["device"], w.device.id().as_str());
    assert_eq!(w.at_hub(&request).await["state"], "approved");
    let audit = w.devbox.audit();
    let approved = audit
        .iter()
        .find(|r| r["action"] == "grant.approved" && r["subject"] == grant.as_str())
        .unwrap();
    assert!(
        approved["data"]["decision"]["sig"].is_string(),
        "{approved}"
    );

    // The device ends it; the box learns of it with its next sync, as the timer makes it.
    let ended = w.device.end("devbox", &grant).await.unwrap();
    assert_eq!(ended.status, 200, "{}", ended.text);
    let (code, v, out) = w.cy(&["approvals", "sync"]).await;
    assert_eq!(
        (code, &v["commands"]),
        (Some(0), &json!(1)),
        "{}",
        show(&out)
    );
    let (_, v, _) = w.cy(&["grant", "show", &grant]).await;
    assert_eq!(v["state"], "ended");
    assert!(!w.devbox.workspaces().join(&grant).exists());
    let live = w
        .device
        .get(&format!("/v1/grants/devbox/{grant}"))
        .await
        .unwrap();
    assert_eq!(live["state"], "ended", "{live}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_waits_for_its_own_answer_and_sees_no_other() {
    if !enabled() {
        return;
    }
    let w = World::new().await;
    let (mine, other) = (w.job("fix-1").await, w.job("fix-2").await);
    w.devbox.become_worker();
    let (child, request) = w.ask_as(Some(&mine)).await;
    let (_, foreign_request) = w.ask_as(Some(&other)).await;
    // The owner answers the other job first; that waits at the hub for the box.
    let note = Some("only for the second job");
    let answer = w
        .device
        .decide(&foreign_request, Verb::Deny, note)
        .await
        .unwrap();
    assert_eq!(answer.status, 200, "{}", answer.text);
    // All a job can get out of the hub with what the box signs for it.
    let (code, v) = w.devbox.call(&json!({
        "op": "sync-out", "parent": mine, "lease": w.devbox.lease(&mine),
    }));
    assert_eq!(code, 0, "{v}");
    let out: SyncOut = serde_json::from_value(v["data"].clone()).unwrap();
    let call = sync_call(&out.signed, Duration::from_secs(5)).unwrap();
    let answer = Http::new(&out.urls).call(call).await.unwrap();
    let answer: Value = serde_json::from_slice(&answer).unwrap();
    assert_eq!(answer["decisions"], json!([]), "{answer}");
    assert!(!answer.to_string().contains(&foreign_request), "{answer}");

    let waiting = w
        .command(Some(&mine), &["grant", "wait", &child, "--timeout", "60s"])
        .spawn()
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let answer = w
        .device
        .decide(&request, Verb::Approve, None)
        .await
        .unwrap();
    assert_eq!(answer.status, 200, "{}", answer.text);
    let (code, v, out) = parsed(waiting.wait_with_output().await.unwrap());
    assert_eq!(code, Some(0), "{}", show(&out));
    assert_eq!(
        (&v["grant"], &v["state"]),
        (&json!(child), &json!("active"))
    );
    assert_eq!(w.at_hub(&request).await["state"], "approved");
    // The other job's answer still waits for whoever may carry it.
    assert_eq!(w.at_hub(&foreign_request).await["state"], "submitted");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_picks_the_scope_of_what_a_job_asks_for() {
    if !enabled() {
        return;
    }
    let w = World::new().await;
    let mine = w.job("fix-1").await;
    w.devbox.become_worker();
    for scope in [Scope::Once, Scope::Job] {
        let mut args = vec!["grant", "fix-1", "--repo", "acme/lib"];
        args.extend(EXPLAINED);
        args.extend(["--", "sh", "-c", "echo ran"]);
        let (code, v, out) = parsed(w.command(Some(&mine), &args).output().await.unwrap());
        assert_eq!(code, Some(3), "{}", show(&out));
        let (child, id) = (text(&v, "grant"), text(&v, "request"));
        let request = w.device.request(&id).await.unwrap();
        assert!(request.subject.offers(scope));
        let constraints = Constraints {
            scope: Some(scope),
            ..Constraints::default()
        };
        let signed = w
            .device
            .sign_decision(&request, Verb::Approve, None, Some(constraints), false)
            .unwrap();
        let answer = w.device.post_decision(&id, &signed).await.unwrap();
        assert_eq!(answer.status, 200, "{}", answer.text);
        let wait = ["grant", "wait", &child, "--timeout", "60s"];
        let (code, v, out) = parsed(w.command(Some(&mine), &wait).output().await.unwrap());
        assert_eq!(code, Some(0), "{}", show(&out));
        assert_eq!(v["scope"], json!(scope));
        // The job's own lease reaches the repository only through an extension.
        let (code, _) = w.devbox.call(&json!({
            "op": "mint", "grant": mine, "lease": w.devbox.lease(&mine),
            "owner": "acme", "repo": "acme/lib",
        }));
        assert_eq!(code, i32::from(scope == Scope::Once));
        if scope == Scope::Once {
            let run = ["run", "--grant", &child];
            let out = w.command(Some(&mine), &run).output().await.unwrap();
            assert_eq!(out.stdout, b"ran\n", "{}", show(&out));
            let out = w.command(Some(&mine), &run).output().await.unwrap();
            assert_eq!(out.status.code(), Some(1), "{}", show(&out));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_box_works_without_its_hub() {
    if !enabled() {
        return;
    }
    let mut w = World::new().await;
    w.hub = None;
    let started = Instant::now();
    let (grant, _) = w.ask().await;
    assert!(started.elapsed() < Duration::from_secs(8));
    let (code, v, out) = w.cy(&["approvals", "sync"]).await;
    assert_eq!(
        (code, &v["reached"]),
        (Some(3), &json!(false)),
        "{}",
        show(&out)
    );
    assert_eq!(v["away"], true, "{v}");
    assert!(v["hub_error"].is_string(), "{v}");
    let waiting = w
        .command(None, &["grant", "wait", &grant, "--timeout", "60s"])
        .spawn()
        .unwrap();
    let (code, v, out) = w.cy(&["deny", &grant, "--note", "not now"]).await;
    assert_eq!(
        (code, &v["state"]),
        (Some(0), &json!("denied")),
        "{}",
        show(&out)
    );
    let (code, v, out) = parsed(waiting.wait_with_output().await.unwrap());
    assert_eq!(code, Some(4), "{}", show(&out));
    assert_eq!(v["note"], "not now");
    drop(w.mac);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_box_that_is_off_the_roster_is_a_fault_not_an_absent_hub() {
    if !enabled() {
        return;
    }
    let w = World::new().await;
    let app = w.mac.app();
    let key = priv_support::unsealed(&w.mac.state);
    // Neither this machine's own box nor a stranger is taken off.
    for name in ["mac", "nas"] {
        assert!(owner::remove_box(&app, &key, name).unwrap().is_none());
    }
    let roster = owner::remove_box(&app, &key, "devbox").unwrap().unwrap();
    assert!(roster.box_named("devbox").is_none() && roster.box_named("mac").is_some());
    assert_eq!(roster.devices.len(), 1);
    let url = roster.hub.urls.clone();
    assert_eq!(owner::publish(&app, &Http::new(&url)).await.unwrap(), None);
    let (code, v, out) = w.cy(&["approvals", "sync"]).await;
    assert_eq!(code, Some(1), "{}", show(&out));
    assert_eq!((&v["reached"], &v["away"]), (&json!(false), &json!(false)));
    assert!(text(&v, "hub_error").contains("unauthenticated"), "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_carries_the_undo_of_its_own_request() {
    if !enabled() {
        return;
    }
    let w = World::new().await;
    let mine = w.job("fix-1").await;
    w.devbox.become_worker();
    let (child, request) = w.ask_as(Some(&mine)).await;
    let mut waiting = w
        .command(Some(&mine), &["grant", "wait", &child, "--timeout", "60s"])
        .spawn()
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    // Nothing but the waiting job talks to the hub for this box.
    let answer = w.device.decide(&request, Verb::Approve, None).await;
    let answer = answer.unwrap().body;
    let left = answer["resolution"]["held"]["left_ms"].as_i64();
    assert!(left.is_some_and(|left| left <= 6000), "{answer}");
    let undone = w.device.about(&request, None).await.unwrap();
    assert_eq!(undone.body["state"], "applied", "{}", undone.text);
    let row = w.at_hub(&request).await;
    assert_eq!(row["state"], "pending", "{row}");
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert!(waiting.try_wait().unwrap().is_none(), "it still waits");
    let audit = w.devbox.audit();
    let of = |action: &str| {
        let theirs = |r: &&Value| r["action"] == action && r["subject"] == child.as_str();
        audit.iter().filter(theirs).count()
    };
    assert_eq!((of("approval.undone"), of("grant.approved")), (1, 0));

    // The same job gets the owner's next answer.
    let note = Some("use the reader profile");
    w.device.decide(&request, Verb::Deny, note).await.unwrap();
    let (code, v, out) = parsed(waiting.wait_with_output().await.unwrap());
    assert_eq!(code, Some(4), "{}", show(&out));
    assert_eq!(v["note"], "use the reader profile");
}
