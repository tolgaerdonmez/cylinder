//! A privileged test box and a fake SSH program.
//!
//! [`PrivBox`] is a directory standing in for a NixOS box with cylinder's module: `etc/cylinder`
//! (the config), `var/lib/cylinder` (the state, `0700`) and `run/cylinder/{workspaces,run}`.
//! `cy-priv` runs directly (no sudo; the test user is the `cylinder` user and an orchestrator)
//! with `CYLINDER_PRIV_TEST_ROOT` pointing at the directory, and `cy` sees the box as
//! privileged through the same variable. Debug builds only: release builds ignore the variable.
//!
//! [`FakeSsh`] maps host names to boxes, records its arguments and environment, and runs the
//! remote command (the box's `cy-priv`) with the box's test root.

#![allow(
    dead_code,
    reason = "each test file that includes this module uses some of it"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

/// Whether these tests can run: the test root is compiled into debug builds only.
pub fn enabled() -> bool {
    cfg!(debug_assertions)
}

pub fn cy_bin() -> PathBuf {
    assert_cmd::cargo::cargo_bin("cy")
}

pub fn cy_priv_bin() -> PathBuf {
    assert_cmd::cargo::cargo_bin("cy-priv")
}

/// This test user's id.
pub fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

/// A privileged box.
pub struct PrivBox {
    pub dir: tempfile::TempDir,
    pub root: PathBuf,
    pub name: String,
    pub github_url: String,
}

/// How to configure a [`PrivBox`].
pub struct BoxSetup<'a> {
    /// The fake GitHub's URL.
    pub github_url: &'a str,
    /// The owner key (hex) the box trusts for signed requests.
    pub owner_key: Option<&'a str>,
    /// `[priv] orchestrators`; default this test user.
    pub orchestrators: Option<Vec<String>>,
    /// Extra config appended to `cylinder.toml`.
    pub extra: &'a str,
}

impl PrivBox {
    pub fn new(name: &str, setup: &BoxSetup<'_>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let b = Self {
            dir,
            root,
            name: name.to_owned(),
            github_url: setup.github_url.to_owned(),
        };
        std::fs::create_dir_all(b.config()).unwrap();
        std::fs::create_dir_all(b.root.join("var/lib")).unwrap();
        std::fs::create_dir(b.state()).unwrap();
        std::fs::set_permissions(b.state(), std::fs::Permissions::from_mode(0o700)).unwrap();
        for d in [b.workspaces(), b.run_root(), b.root.join("home")] {
            std::fs::create_dir_all(&d).unwrap();
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o750)).unwrap();
        }
        b.write_config(setup);
        b
    }

    pub fn config(&self) -> PathBuf {
        self.root.join("etc/cylinder")
    }

    pub fn state(&self) -> PathBuf {
        self.root.join("var/lib/cylinder")
    }

    pub fn workspaces(&self) -> PathBuf {
        self.root.join("run/cylinder/workspaces")
    }

    pub fn run_root(&self) -> PathBuf {
        self.root.join("run/cylinder/run")
    }

    pub fn write_config(&self, setup: &BoxSetup<'_>) {
        let orchestrators = setup
            .orchestrators
            .clone()
            .unwrap_or_else(|| vec![format!("uid:{}", uid())]);
        let list = |v: &[String]| {
            v.iter()
                .map(|s| format!("\"{s}\""))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let owner_key = setup
            .owner_key
            .map(|k| format!("owner_key = \"{k}\"\n"))
            .unwrap_or_default();
        let text = format!(
            r#"box = "{name}"

[identity]
name = "Ada Dev"
email = "ada@example.com"

[workspace]
cy = "{cy}"

[priv]
command = ["{cy_priv}"]
orchestrators = [{orchestrators}]
path = "{path}"

[plugins.github-app.config]
mode = "app-bot"
api_url = "{url}"
web_url = "{url}"
owner = "ada"

[plugins.github-app.config.accounts]
acme = 1001
other = 2002

[plugins.secrets-sops.config]
{owner_key}
{extra}
"#,
            name = self.name,
            cy = cy_bin().display(),
            cy_priv = cy_priv_bin().display(),
            orchestrators = list(&orchestrators),
            path = std::env::var("PATH").unwrap_or_default(),
            url = setup.github_url,
            extra = setup.extra,
        );
        std::fs::write(self.config().join("cylinder.toml"), text).unwrap();
    }

    /// Adds `lines` to the `[priv]` section of the box's config.
    pub fn set_priv(&self, lines: &str) {
        let file = self.config().join("cylinder.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        let text = text.replacen("[priv]\n", &format!("[priv]\n{lines}\n"), 1);
        std::fs::write(file, text).unwrap();
    }

    /// Writes the box's user database (`etc/passwd` under the test root): `(name, uid)`.
    pub fn write_passwd(&self, users: &[(&str, u32)]) {
        let dir = self.root.join("etc");
        std::fs::create_dir_all(&dir).unwrap();
        let text = users
            .iter()
            .map(|(name, id)| format!("{name}:x:{id}:{id}::/home/{name}:/bin/sh"))
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(dir.join("passwd"), text).unwrap();
    }

    /// `cy-priv` with only the test root (and a PATH that has git) in its environment.
    pub fn priv_cmd(&self) -> Command {
        let mut cmd = Command::new(cy_priv_bin());
        cmd.env_clear()
            .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
            .env("CYLINDER_PRIV_TEST_ROOT", &self.root)
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .current_dir(&self.root);
        cmd
    }

    /// Runs `cy-priv` with `request` on stdin (`v` added); returns the exit code and answer.
    pub fn call_with(&self, cmd: &mut Command, request: &Value) -> (i32, Value) {
        let mut request = request.clone();
        if request.get("v").is_none() {
            request["v"] = Value::from(1);
        }
        self.call_raw(cmd, request.to_string().as_bytes())
    }

    pub fn call_raw(&self, cmd: &mut Command, bytes: &[u8]) -> (i32, Value) {
        use std::io::Write as _;
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let _ = stdin.write_all(bytes);
        drop(stdin);
        let out = child.wait_with_output().unwrap();
        let value = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| {
            panic!(
                "cy-priv on {} answered no JSON: {}",
                self.name,
                crate::priv_support::show(&out)
            )
        });
        (out.status.code().unwrap_or(-1), value)
    }

    pub fn call(&self, request: &Value) -> (i32, Value) {
        self.call_with(&mut self.priv_cmd(), request)
    }

    /// `cy` on this box (privileged client mode), as an orchestrator or job would run it.
    pub fn cy(&self) -> Command {
        let mut cmd = Command::new(cy_bin());
        cmd.env_clear()
            .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
            .env("CYLINDER_PRIV_TEST_ROOT", &self.root)
            .env("CYLINDER_NO_TTY", "1")
            .env("HOME", self.root.join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", std::env::var("PATH").unwrap_or_default());
        cmd
    }

    /// `cy --json <args>` on this box.
    pub fn json(&self, args: &[&str]) -> (Option<i32>, Value, Output) {
        let out = self.cy().arg("--json").args(args).output().unwrap();
        let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (out.status.code(), v, out)
    }

    /// Stores an App in the box's root store as `cy-priv receive` would.
    pub fn store_app(&self, app_id: u64, slug: &str, client_id: &str, key_pem: &str) {
        let root = self.state().join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let record = serde_json::json!({
            "box": self.name, "app_id": app_id, "slug": slug, "client_id": client_id,
            "html_url": format!("{}/apps/{slug}", self.github_url),
            "client_secret": "fake-client-secret-box", "key_pem": key_pem, "stored_at": 0,
        });
        let path = root.join("app.json");
        std::fs::write(&path, record.to_string()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    /// The workspace environment of a grant on this box, from its `env` file.
    pub fn workspace_env(&self, grant: &str) -> Vec<(String, String)> {
        let text = std::fs::read_to_string(self.workspaces().join(grant).join("env")).unwrap();
        text.lines()
            .filter_map(|l| l.strip_prefix("export "))
            .filter_map(|l| l.split_once('='))
            .filter(|(k, _)| *k != "PATH")
            .map(|(k, v)| (k.to_owned(), v.trim_matches('\'').replace("'\\''", "'")))
            .collect()
    }

    /// `git` as a worker on this box: the workspace environment, its `bin/` first on `PATH`,
    /// and the test root so the workspace's `cy` finds `cy-priv`.
    pub fn git_as(&self, grant: &str, args: &[&str], cwd: &Path) -> Output {
        Command::new("git")
            .env_clear()
            .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
            .envs(self.workspace_env(grant))
            .env("CYLINDER_PRIV_TEST_ROOT", &self.root)
            .env("HOME", self.root.join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.workspaces().join(grant).join("bin").display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap()
    }

    /// Runs `sql` on the box's database.
    pub fn sql(&self, sql: &str, args: &[&dyn rusqlite::ToSql]) {
        let journal = cylinder::state::open_with(&self.state(), &self.workspaces()).unwrap();
        journal.store().raw().execute(sql, args).unwrap();
    }

    /// Makes `child` a grant that the job of `parent` asked for.
    pub fn adopt(&self, parent: &str, child: &str) {
        self.sql(
            "UPDATE grants SET requester = 'job', request = json_set(request, '$.parent', ?1)
             WHERE id = ?2",
            &[&parent, &child],
        );
    }

    /// The lease of a grant, as its job reads it.
    pub fn lease(&self, grant: &str) -> String {
        std::fs::read_to_string(self.workspaces().join(grant).join("lease")).unwrap()
    }

    /// From now on this test user is the box's worker and no orchestrator.
    pub fn become_worker(&self) {
        self.write_passwd(&[("agentw", uid())]);
        self.set_priv("worker = \"agentw\"");
    }

    /// Every audit record on this box.
    pub fn audit(&self) -> Vec<Value> {
        let journal = cylinder::state::open_with(&self.state(), &self.workspaces()).unwrap();
        cylinder_core::audit::records(journal.store())
            .unwrap()
            .into_iter()
            .map(|r| {
                serde_json::json!({
                    "action": r.action, "subject": r.subject, "plugin": r.plugin,
                    "data": serde_json::from_str::<Value>(&r.data).unwrap_or(Value::Null),
                })
            })
            .collect()
    }
}

/// A fake `ssh` that runs the remote command on a [`PrivBox`] chosen by host name.
pub struct FakeSsh {
    pub dir: tempfile::TempDir,
}

impl FakeSsh {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        std::fs::create_dir(path.join("hosts")).unwrap();
        let script = format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> '{log}'
env >> '{envlog}'
host=
while [ $# -gt 0 ]; do
  case "$1" in
    -T) shift ;;
    -o) shift 2 ;;
    --) shift; break ;;
    *) host=$1; shift ;;
  esac
done
root=$(cat '{hosts}'/"$host" 2>/dev/null) || {{ echo "ssh: Could not resolve hostname $host" >&2; exit 255; }}
exec env -i CYLINDER_PRIV_TEST_ROOT="$root" PATH="$PATH" HOME="$root/home" ${{SSL_CERT_FILE:+"SSL_CERT_FILE=$SSL_CERT_FILE"}} "$@"
"#,
            log = path.join("argv.log").display(),
            envlog = path.join("env.log").display(),
            hosts = path.join("hosts").display(),
        );
        let file = path.join("ssh");
        std::fs::write(&file, script).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self { dir }
    }

    pub fn program(&self) -> PathBuf {
        self.dir.path().join("ssh")
    }

    pub fn add(&self, host: &str, b: &PrivBox) {
        std::fs::write(
            self.dir.path().join("hosts").join(host),
            b.root.display().to_string(),
        )
        .unwrap();
    }

    pub fn remove(&self, host: &str) {
        let _ = std::fs::remove_file(self.dir.path().join("hosts").join(host));
    }

    /// The owner config section that sends `boxes-ssh` through this fake.
    pub fn config(&self) -> String {
        format!(
            "[plugins.boxes-ssh.config]\nssh = \"{}\"\nremote = [\"{}\"]\n",
            self.program().display(),
            cy_priv_bin().display()
        )
    }

    pub fn argv(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("argv.log")).unwrap_or_default()
    }

    pub fn env(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("env.log")).unwrap_or_default()
    }
}

/// Whether any file under `dir` contains `needle`.
pub fn any_file_contains(dir: &Path, needle: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if meta.is_dir() {
            if let Some(found) = any_file_contains(&path, needle) {
                return Some(found);
            }
        } else if meta.is_file()
            && std::fs::read(&path).is_ok_and(|b| String::from_utf8_lossy(&b).contains(needle))
        {
            return Some(path);
        }
    }
    None
}

/// A new RSA key pair `(private PEM, public PEM)`.
pub fn rsa_pair() -> (String, String) {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("k.pem");
    let ok = Command::new("openssl")
        .args(["genrsa", "-out"])
        .arg(&key)
        .arg("2048")
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(ok.success());
    let public = Command::new("openssl")
        .args(["rsa", "-pubout", "-in"])
        .arg(&key)
        .stderr(Stdio::null())
        .output()
        .unwrap();
    (
        std::fs::read_to_string(&key).unwrap(),
        String::from_utf8(public.stdout).unwrap(),
    )
}

pub fn show(out: &Output) -> String {
    format!(
        "status {:?}\nstdout: {}\nstderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The owner's passphrase in these tests.
pub const PASSPHRASE: &str = "correct horse battery staple";

/// Creates the owner signing key in `state` (sealed with [`PASSPHRASE`]) and a passphrase file
/// in `dir`; returns the public key (hex) and the file.
pub fn owner_key(state: &Path, dir: &Path) -> (String, PathBuf) {
    let public = cylinder::secrets::identity::create_owner_key(
        state,
        &cylinder::secrets::Value::new(PASSPHRASE.to_owned()),
    )
    .unwrap();
    let file = dir.join("owner-passphrase");
    std::fs::write(&file, format!("{PASSPHRASE}\n")).unwrap();
    (public, file)
}

/// The unsealed owner signing key in `state`.
pub fn unsealed(state: &Path) -> ed25519_dalek::SigningKey {
    cylinder::secrets::identity::unseal_owner_key(
        state,
        &cylinder::secrets::Value::new(PASSPHRASE.to_owned()),
    )
    .unwrap()
}

/// `op` as the JSON request `cy-priv` reads.
pub fn request(op: &cylinder::privileged::request::Op) -> Vec<u8> {
    cylinder::privileged::request::encode(op)
}
