//! Test harness: a temporary box with its own state, config, workspaces and HOME, a fake GitHub
//! with two allowlisted accounts, and this box's App imported through `cy github import`.

#![allow(
    dead_code,
    reason = "each test file that includes this module uses some of it"
)]

pub mod fake_github;

use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, OnceLock};

use assert_cmd::Command;
use cylinder::app::App;
use cylinder::clock::{Clock, SystemClock};
use serde_json::{Value, json};

pub use fake_github::{Fake, Inst};

/// The fake App's client id.
pub const CLIENT_ID: &str = "Iv1fakeclientid0001";
/// The fake App's client secret.
pub const CLIENT_SECRET: &str = "fake-client-secret-0123456789abcdef";

/// An explanation, for requests that need the owner.
pub const EXPLAINED: [&str; 4] = [
    "--what",
    "Change the parser",
    "--why",
    "The release build fails",
];

fn keypair() -> &'static (String, String) {
    static PAIR: OnceLock<(String, String)> = OnceLock::new();
    PAIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("k.pem");
        let ok = std::process::Command::new("openssl")
            .args(["genrsa", "-out"])
            .arg(&key)
            .arg("2048")
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(ok.success(), "openssl genrsa");
        let public = std::process::Command::new("openssl")
            .args(["rsa", "-pubout", "-in"])
            .arg(&key)
            .stderr(std::process::Stdio::null())
            .output()
            .unwrap();
        (
            std::fs::read_to_string(&key).unwrap(),
            String::from_utf8(public.stdout).unwrap(),
        )
    })
}

/// The test RSA private key PEM.
pub fn private_pem() -> &'static str {
    &keypair().0
}

/// A temporary box.
pub struct Env {
    pub dir: tempfile::TempDir,
    pub state: PathBuf,
    pub config: PathBuf,
    pub ws: PathBuf,
    pub home: PathBuf,
    pub git_root: PathBuf,
    pub bin: PathBuf,
    pub fake: Fake,
    pub meta: PathBuf,
    pub key: PathBuf,
    pub user_token: PathBuf,
    pub mode: &'static str,
}

/// How to set up an [`Env`].
pub struct Setup {
    pub mode: &'static str,
    pub import_user_token: bool,
    pub extra_config: String,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            mode: "user",
            import_user_token: true,
            extra_config: String::new(),
        }
    }
}

impl Env {
    /// A box in user mode with the App and a user token imported.
    pub fn new() -> Self {
        Self::with(&Setup::default())
    }

    /// A box in `app-bot` mode.
    pub fn app_bot() -> Self {
        Self::with(&Setup {
            mode: "app-bot",
            ..Setup::default()
        })
    }

    pub fn with(setup: &Setup) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let state = root.join("state");
        let config = root.join("config");
        let ws = root.join("ws");
        let home = root.join("home");
        let git_root = root.join("git");
        let bin = root.join("bin");
        for d in [&config, &home, &git_root, &bin] {
            std::fs::create_dir_all(d).unwrap();
        }
        let (private, public) = keypair();
        let fake = Fake::start(CLIENT_ID, CLIENT_SECRET, public, git_root.clone());
        {
            let mut st = fake.state();
            st.installations.push(Inst {
                id: 11,
                login: "acme".to_owned(),
                account_id: 1001,
                repos: vec!["app".to_owned(), "lib".to_owned()],
            });
            st.installations.push(Inst {
                id: 22,
                login: "other".to_owned(),
                account_id: 2002,
                repos: vec!["site".to_owned()],
            });
            st.installations.push(Inst {
                id: 33,
                login: "stranger".to_owned(),
                account_id: 3003,
                repos: vec!["x".to_owned()],
            });
        }
        let env = Self {
            meta: root.join("meta.json"),
            key: root.join("key.pem"),
            user_token: root.join("user-token.json"),
            dir,
            state,
            config,
            ws,
            home,
            git_root,
            bin,
            fake,
            mode: setup.mode,
        };
        env.write_config(&setup.extra_config);
        std::fs::write(
            &env.meta,
            json!({
                "id": 77,
                "slug": "dev-mac",
                "client_id": CLIENT_ID,
                "client_secret": CLIENT_SECRET,
                "html_url": format!("{}/apps/dev-mac", env.fake.url),
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(&env.key, private).unwrap();
        let (access, refresh) = env.fake.state().issue_user();
        std::fs::write(
            &env.user_token,
            json!({
                "access_token": access,
                "expires_in": 28800,
                "refresh_token": refresh,
                "refresh_token_expires_in": 15_811_200,
                "token_type": "bearer",
                "scope": "",
                "obtained_at": jiff::Timestamp::now().as_second(),
            })
            .to_string(),
        )
        .unwrap();
        let mut import = env.cy();
        import.args(["github", "import", "--box", "mac", "--metadata"]);
        import.arg(&env.meta).arg("--key").arg(&env.key);
        if setup.import_user_token {
            import.arg("--user-token").arg(&env.user_token);
        }
        let out = import.output().unwrap();
        assert!(out.status.success(), "import: {}", show(&out));
        env
    }

    /// Rewrites `cylinder.toml` with `extra` appended.
    pub fn write_config(&self, extra: &str) {
        let cy = assert_cmd::cargo::cargo_bin("cy");
        self.write_config_with_cy(extra, &cy);
    }

    pub fn write_config_with_cy(&self, extra: &str, cy: &Path) {
        let text = format!(
            r#"box = "mac"

[identity]
name = "Ada Dev"
email = "ada@example.com"

[workspace]
root = "{ws}"
cy = "{cy}"

[plugins.github-app.config]
mode = "{mode}"
api_url = "{url}"
web_url = "{url}"
owner = "ada"

[plugins.github-app.config.accounts]
acme = 1001
other = 2002

{extra}
"#,
            ws = self.ws.display(),
            cy = cy.display(),
            mode = self.mode,
            url = self.fake.url,
        );
        std::fs::write(self.config.join("cylinder.toml"), text).unwrap();
    }

    /// `cy` with this box's environment and nothing else.
    pub fn cy(&self) -> Command {
        let mut cmd = Command::cargo_bin("cy").unwrap();
        cmd.env_clear()
            .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
            .env("CYLINDER_STATE_DIR", &self.state)
            .env("CYLINDER_CONFIG_DIR", &self.config)
            .env("CYLINDER_NO_TTY", "1")
            .env("HOME", &self.home)
            .env("GH_CONFIG_DIR", self.home.join("gh"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("TMPDIR", self.dir.path())
            .env("PATH", self.path());
        cmd
    }

    /// `cy` as a plain process (for long-running commands), with the same environment.
    pub fn cy_process(&self) -> std::process::Command {
        let mut cmd = std::process::Command::new(assert_cmd::cargo::cargo_bin("cy"));
        cmd.env_clear()
            .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
            .env("CYLINDER_STATE_DIR", &self.state)
            .env("CYLINDER_CONFIG_DIR", &self.config)
            .env("CYLINDER_NO_TTY", "1")
            .env("HOME", &self.home)
            .env("GH_CONFIG_DIR", self.home.join("gh"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("TMPDIR", self.dir.path())
            .env("PATH", self.path());
        cmd
    }

    /// `PATH` with the fake-bin directory first.
    pub fn path(&self) -> String {
        format!(
            "{}:{}",
            self.bin.display(),
            std::env::var("PATH").unwrap_or_default()
        )
    }

    /// A plain command (git, sh) with this box's HOME and PATH and the given extra environment.
    pub fn cmd(&self, program: &str) -> std::process::Command {
        let mut cmd = std::process::Command::new(program);
        cmd.env_clear()
            .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
            .env("HOME", &self.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", self.path())
            .env("TMPDIR", self.dir.path());
        cmd
    }

    /// The library view of this box.
    pub fn app(&self) -> App {
        self.app_with(Arc::new(SystemClock))
    }

    pub fn app_with(&self, clock: Arc<dyn Clock>) -> App {
        App::new(&self.state, &self.config, clock).unwrap()
    }

    /// `cy --json <args>`, parsed.
    pub fn json(&self, args: &[&str]) -> (Option<i32>, Value, Output) {
        let out = self.cy().arg("--json").args(args).output().unwrap();
        let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (out.status.code(), v, out)
    }

    /// Requests a grant and returns its JSON (asserting the exit code). A request expected to
    /// stay pending is explained.
    pub fn grant(&self, args: &[&str], code: i32) -> Value {
        let mut all = vec!["grant"];
        all.extend_from_slice(args);
        if code == 3 {
            all.extend(EXPLAINED);
        }
        let (status, v, out) = self.json(&all);
        assert_eq!(status, Some(code), "grant {args:?}: {}", show(&out));
        v
    }

    /// Creates a bare repository `owner/name.git` with one commit on `main`.
    pub fn bare_repo(&self, owner: &str, name: &str) -> PathBuf {
        let bare = self.git_root.join(owner).join(format!("{name}.git"));
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        let run = |args: &[&str], cwd: &Path| {
            let out = self
                .cmd("git")
                .args(args)
                .current_dir(cwd)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", show(&out));
        };
        run(
            &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
            &self.git_root,
        );
        run(&["config", "http.receivepack", "true"], &bare);
        let seed = self.dir.path().join(format!("seed-{owner}-{name}"));
        run(
            &["init", "-q", "-b", "main", seed.to_str().unwrap()],
            self.dir.path(),
        );
        std::fs::write(seed.join("README"), "seed\n").unwrap();
        run(&["add", "README"], &seed);
        run(
            &[
                "-c",
                "user.name=seed",
                "-c",
                "user.email=seed@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "seed",
            ],
            &seed,
        );
        run(&["push", "-q", bare.to_str().unwrap(), "main"], &seed);
        bare
    }

    /// The workspace environment of a grant, as `(key, value)` pairs from its `env` file.
    pub fn workspace_env(&self, grant: &str) -> Vec<(String, String)> {
        let text = std::fs::read_to_string(self.ws.join(grant).join("env")).unwrap();
        text.lines()
            .filter_map(|l| l.strip_prefix("export "))
            .filter_map(|l| l.split_once('='))
            .filter(|(k, _)| *k != "PATH")
            .map(|(k, v)| {
                let v = v.trim_matches('\'').replace("'\\''", "'");
                (k.to_owned(), v)
            })
            .collect()
    }

    /// `git` run with a grant's workspace environment (as a worker would).
    pub fn git_as(&self, grant: &str, args: &[&str], cwd: &Path) -> Output {
        let mut cmd = self.cmd("git");
        cmd.envs(self.workspace_env(grant))
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.ws.join(grant).join("bin").display(),
                    self.path()
                ),
            )
            .args(args)
            .current_dir(cwd);
        cmd.output().unwrap()
    }

    /// Writes an executable script into the fake-bin directory.
    pub fn fake_bin(&self, name: &str, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let path = self.bin.join(name);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Every audit record as JSON.
    pub fn audit(&self) -> Vec<Value> {
        let journal = cylinder::state::open_with(&self.state, &self.ws).unwrap();
        cylinder_core::audit::records(journal.store())
            .unwrap()
            .into_iter()
            .map(|r| {
                json!({
                    "action": r.action, "subject": r.subject, "plugin": r.plugin,
                    "data": serde_json::from_str::<Value>(&r.data).unwrap_or(Value::Null),
                })
            })
            .collect()
    }
}

/// An output's stdout and stderr, for assertion messages.
pub fn show(out: &Output) -> String {
    format!(
        "status {:?}\nstdout: {}\nstderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}
