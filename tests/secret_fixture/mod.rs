//! A secrets fixture: a project with an origin and the owner's checkout, a state and config
//! directory, throwaway age identities, a sealed owner key, a fake `op` that counts its calls
//! and a sops wrapper that records every argument list before running the real sops.

#![allow(
    dead_code,
    reason = "each test file that includes this module uses some of it"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use cylinder::kernel::Capability;
use cylinder::project::ProjectId;
use cylinder::secrets::identity::{self, Identity};
use cylinder::secrets::{SecretSet, Value};

#[path = "../fixture/mod.rs"]
mod fixture;

pub use fixture::{Project, git};

/// The owner's passphrase in the tests.
pub const PASSPHRASE: &str = "correct horse battery staple";

/// A fake secret that must never appear in any output.
pub const PLANTED: &str = "ghs_PLANTEDfakeSECRET0123456789";

/// The real sops program on `PATH`.
pub fn real_sops() -> PathBuf {
    std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|d| d.join("sops"))
                .find(|p| p.is_file())
        })
        .expect("these tests need sops 3.10 or newer on PATH")
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub struct Env {
    pub project: Project,
    pub owner: Identity,
    pub devbox: Identity,
    pub mac: String,
    pub owner_key: String,
}

impl Env {
    /// A project with an empty policy, this box ("mac") with an identity, an owner key, a
    /// configured owner config and `cy secret init` done in the checkout.
    pub fn new() -> Self {
        let project = Project::new("main", "");
        let owner = Identity::generate();
        let devbox = Identity::generate();
        let root = project.root.path().to_path_buf();
        std::fs::write(root.join("owner.key"), owner.to_file().as_bytes()).unwrap();
        std::fs::write(root.join("passphrase"), format!("{PASSPHRASE}\n")).unwrap();
        script(
            &root.join("op"),
            &format!(
                "echo \"$@\" >> '{log}'\ncat '{key}'\n",
                log = root.join("op.log").display(),
                key = root.join("owner.key").display()
            ),
        );
        script(
            &root.join("sops"),
            &format!(
                "for a in \"$@\"; do printf '%s\\037' \"$a\" >> '{log}'; done\nprintf '\\n' >> \
                 '{log}'\nenv | sed 's/=.*//' | sort | tr '\\n' ' ' >> '{envlog}'\nprintf '%s \
                 \\n' \"HOME=$HOME\" >> '{envlog}'\nexec '{real}' \"$@\"\n",
                log = root.join("sops.log").display(),
                envlog = root.join("sops-env.log").display(),
                real = real_sops().display()
            ),
        );
        let mac = identity::box_identity(&project.state(), true)
            .unwrap()
            .recipient()
            .to_owned();
        let owner_key =
            identity::create_owner_key(&project.state(), &Value::new(PASSPHRASE.to_owned()))
                .unwrap();
        let env = Self {
            project,
            owner,
            devbox,
            mac,
            owner_key,
        };
        env.configure("");
        let (code, _, err) = env.run(&[
            "secret",
            "init",
            "--project",
            "acme/app",
            "--owner",
            env.owner.recipient(),
        ]);
        assert_eq!(code, 0, "{err}");
        env
    }

    pub fn root(&self) -> &Path {
        self.project.root.path()
    }

    pub fn work(&self) -> &Path {
        &self.project.work
    }

    pub fn config_dir(&self) -> PathBuf {
        self.root().join("config")
    }

    /// Writes the owner config with the secrets settings and `extra` appended to its section.
    pub fn configure(&self, extra: &str) {
        self.configure_top("", extra);
    }

    /// Like [`Env::configure`], with `top` (top-level keys such as `box`) written first.
    pub fn configure_top(&self, top: &str, extra: &str) {
        let dir = self.config_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("cylinder.toml"),
            format!(
                "{top}[projects.\"acme/app\"]\nurl = \"{url}\"\n\n[plugins.secrets-sops.config]\nsops \
                 = \"{sops}\"\nop = \"{op}\"\nowner_identity = \"op://vault/owner/age\"\n\
                 owner_key = \"{key}\"\n{extra}",
                url = self.project.url(),
                sops = self.root().join("sops").display(),
                op = self.root().join("op").display(),
                key = self.owner_key,
            ),
        )
        .unwrap();
    }

    /// `cy` with a clean environment, run in the checkout.
    pub fn cy(&self) -> Command {
        let mut cmd = Command::cargo_bin("cy").unwrap();
        cmd.env_clear()
            .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
            .env("CYLINDER_STATE_DIR", self.project.state())
            .env("CYLINDER_CONFIG_DIR", self.config_dir())
            .env("HOME", self.root())
            .env("GH_TOKEN", PLANTED)
            .env("CYLINDER_NO_TTY", "1")
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            // `cy` as cargo links it is not hardened; debug builds may still run `cy bind`.
            .env("CYLINDER_TEST_ALLOW_UNHARDENED", "1")
            .current_dir(self.work());
        cmd
    }

    /// Runs `cy args`; returns exit code, stdout, stderr, after checking that neither output
    /// holds the planted secret.
    pub fn run_with(&self, args: &[&str], stdin: Option<&str>) -> (i32, String, String) {
        let mut cmd = self.cy();
        cmd.args(args);
        cmd.write_stdin(stdin.unwrap_or(""));
        let out = cmd.output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(
            !stdout.contains(PLANTED) && !stderr.contains(PLANTED),
            "planted secret printed:\n{stdout}\n{stderr}"
        );
        (out.status.code().unwrap_or(-1), stdout, stderr)
    }

    pub fn run(&self, args: &[&str]) -> (i32, String, String) {
        self.run_with(args, None)
    }

    /// An owner write with the passphrase file; asserts success and returns the JSON report.
    pub fn owner(&self, args: &[&str], stdin: Option<&str>) -> serde_json::Value {
        let mut all: Vec<&str> = args.to_vec();
        let pass = self.root().join("passphrase");
        let pass = pass.to_str().unwrap();
        all.extend(["--passphrase-file", pass, "--json"]);
        let (code, out, err) = self.run_with(&all, stdin);
        assert_eq!(code, 0, "cy {args:?}: {out}\n{err}");
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"))
    }

    /// `cy secret set <file> <key>` with `value` on stdin.
    pub fn set(&self, file: &str, key: &str, value: &str) -> serde_json::Value {
        self.owner(&["secret", "set", file, key], Some(value))
    }

    /// Commits the checkout and pushes it to the default branch.
    pub fn publish(&self, message: &str) {
        git(self.work(), &["add", "-A"]);
        git(
            self.work(),
            &["commit", "--quiet", "--allow-empty", "-m", message],
        );
        git(self.work(), &["push", "--quiet", "origin", "main"]);
    }

    /// The text of a file in the checkout.
    pub fn text(&self, relative: &str) -> String {
        std::fs::read_to_string(self.work().join(relative)).unwrap()
    }

    /// How many times the fake `op` ran.
    pub fn op_calls(&self) -> usize {
        std::fs::read_to_string(self.root().join("op.log")).map_or(0, |t| t.lines().count())
    }

    /// Every recorded sops argument list.
    pub fn sops_calls(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.root().join("sops.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| {
                l.split('\u{1f}')
                    .filter(|a| !a.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .collect()
    }

    /// The environment variable names (and `HOME=` value) of every recorded sops call.
    pub fn sops_envs(&self) -> Vec<String> {
        std::fs::read_to_string(self.root().join("sops-env.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// This box's identity.
    pub fn mac_identity(&self) -> Identity {
        identity::box_identity(&self.project.state(), false).unwrap()
    }

    /// Reads granted secrets through the `secrets` service, as a grant would.
    pub fn read(&self, caps: &[&str]) -> Result<SecretSet, String> {
        let app = cylinder::app::App::new(
            &self.project.state(),
            &self.config_dir(),
            std::sync::Arc::new(cylinder::clock::SystemClock),
        )
        .unwrap();
        let caps: Vec<Capability> = caps.iter().map(|c| Capability::parse(c).unwrap()).collect();
        let id = ProjectId::parse("acme/app").unwrap();
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async move {
                let host = cylinder::host::Host::boot(&app, None).await.unwrap();
                host.plugins.as_ref().expect("plugins load");
                let secrets = host.secrets().expect("secrets service");
                secrets.read(&id, &caps).await
            })
    }
}

/// Whether `identity` decrypts the sops file `text`, using the real sops with a clean
/// environment.
pub fn decrypts(identity: &Identity, text: &str) -> bool {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".sops.yaml");
    std::fs::write(&config, "creation_rules: []\n").unwrap();
    let out = std::process::Command::new(real_sops())
        .env_clear()
        .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
        .env("HOME", home.path())
        .env("SOPS_AGE_KEY", identity.expose())
        .args(["--config", config.to_str().unwrap()])
        .args([
            "decrypt",
            "--input-type",
            "json",
            "--output-type",
            "json",
            "/dev/stdin",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write as _;
            child.stdin.take().unwrap().write_all(text.as_bytes())?;
            child.wait_with_output()
        })
        .unwrap();
    out.status.success()
}

/// The decrypted JSON of `text` as `identity`.
pub fn decrypt(identity: &Identity, text: &str) -> serde_json::Value {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".sops.yaml");
    std::fs::write(&config, "creation_rules: []\n").unwrap();
    let mut child = std::process::Command::new(real_sops())
        .env_clear()
        .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
        .env("HOME", home.path())
        .env("SOPS_AGE_KEY", identity.expose())
        .args(["--config", config.to_str().unwrap()])
        .args([
            "decrypt",
            "--input-type",
            "json",
            "--output-type",
            "json",
            "/dev/stdin",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write as _;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}
