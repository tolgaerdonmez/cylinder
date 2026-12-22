//! Shell-script fakes for `kubectl` and `gh`, so the k8s and ssh-keys tests run anywhere `/bin/sh`
//! does (including the nix build sandbox), and a sandboxed `cy` home for driving the CLI.

#![allow(
    dead_code,
    reason = "each test file that includes this module uses some of it"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use assert_cmd::Command;

/// A temporary home: state dir, owner config dir and a directory for the fakes' fixtures.
pub struct Home {
    pub dir: tempfile::TempDir,
}

impl Home {
    pub fn new() -> Self {
        let home = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir_all(home.config()).unwrap();
        std::fs::create_dir_all(home.fix()).unwrap();
        home
    }

    pub fn state(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    pub fn config(&self) -> PathBuf {
        self.dir.path().join("config")
    }

    /// Where the fakes read fixtures and write their logs.
    pub fn fix(&self) -> PathBuf {
        self.dir.path().join("fix")
    }

    /// Writes the owner's `cylinder.toml` and `policy.toml`.
    pub fn configure(&self, config: &str, policy: &str) {
        std::fs::write(self.config().join("cylinder.toml"), config).unwrap();
        std::fs::write(self.config().join("policy.toml"), policy).unwrap();
    }

    /// `cy` with only this home's state and config, `PATH`, and the given extra variables.
    pub fn cy(&self) -> Command {
        let mut cmd = Command::cargo_bin("cy").unwrap();
        cmd.env_clear()
            .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
            .env("CYLINDER_STATE_DIR", self.state())
            .env("CYLINDER_CONFIG_DIR", self.config())
            .env("HOME", self.dir.path().join("home"))
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        cmd
    }

    pub fn log(&self, name: &str) -> String {
        std::fs::read_to_string(self.fix().join(name)).unwrap_or_default()
    }
}

/// Runs a command, returning (exit code, stdout, stderr).
pub fn run(cmd: &mut Command) -> (i32, String, String) {
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A fake `kubectl` answering from fixtures in `fix`:
///
/// - `config view` prints the kubeconfig file it was given;
/// - `create -f -` (a rules review) prints `rules.<token>.<namespace>` or `rules.<token>`;
/// - `create token <account>` prints a token request with the content of `token.<account>` (else
///   `viewtoken`) when `mint.<token>` exists, else fails as forbidden.
///
/// Every call appends its arguments to `kubectl.log` and its environment to `kubectl.env`.
pub fn kubectl(fix: &Path) -> PathBuf {
    let path = fix.join("kubectl");
    script(
        &path,
        &format!(
            r#"#!/bin/sh
FIX='{fix}'
printf '%s\n' "$*" >> "$FIX/kubectl.log"
env >> "$FIX/kubectl.env"
kc=""
for a in "$@"; do
  case "$a" in
    --kubeconfig=*) kc="${{a#--kubeconfig=}}";;
  esac
done
case " $* " in
  *" config view "*) cat "$kc"; exit 0;;
esac
tok=$(sed -n 's/.*"token": *"\([^"]*\)".*/\1/p' "$kc" | head -n 1)
case " $* " in
  *" create token "*)
    if [ -f "$FIX/mint.$tok" ]; then
      sa=""; prev=""
      for a in "$@"; do [ "$prev" = token ] && sa="$a"; prev="$a"; done
      minted="$FIX/viewtoken"
      [ -f "$FIX/token.$sa" ] && minted="$FIX/token.$sa"
      printf '{{"status":{{"token":"%s","expirationTimestamp":"2026-10-19T05:00:00Z"}}}}' "$(cat "$minted")"
      exit 0
    fi
    echo 'error: failed to create token: forbidden' >&2; exit 1;;
  *" create "*)
    body=$(cat)
    ns=$(printf '%s' "$body" | sed -n 's/.*"namespace": *"\([^"]*\)".*/\1/p')
    if [ -f "$FIX/rules.$tok.$ns" ]; then cat "$FIX/rules.$tok.$ns"; exit 0; fi
    if [ -f "$FIX/rules.$tok" ]; then cat "$FIX/rules.$tok"; exit 0; fi
    echo 'error: You must be logged in to the server (Unauthorized)' >&2; exit 1;;
esac
echo "fake kubectl: unexpected $*" >&2
exit 2
"#,
            fix = fix.display()
        ),
    );
    path
}

/// A fake `gh` serving `gh api` for `user/keys` and `user/ssh_signing_keys` from line files
/// `<endpoint>.lines` (one JSON object per line), appending on `POST`. Every call appends its
/// arguments to `gh.log`. With a `gh.fail` file present every call fails.
pub fn gh(fix: &Path) -> PathBuf {
    let path = fix.join("gh");
    script(
        &path,
        &format!(
            r#"#!/bin/sh
FIX='{fix}'
printf '%s\n' "$*" >> "$FIX/gh.log"
if [ -f "$FIX/gh.fail" ]; then echo 'HTTP 401: Bad credentials' >&2; exit 1; fi
[ "$1" = api ] || {{ echo "fake gh: unexpected $*" >&2; exit 2; }}
shift
method=GET; endpoint=""; title=""; key=""; prev=""
for a in "$@"; do
  case "$prev" in
    -X) method="$a";;
    -f) case "$a" in title=*) title="${{a#title=}}";; key=*) key="${{a#key=}}";; esac;;
  esac
  case "$a" in
    user/*) endpoint="$a";;
  esac
  prev="$a"
done
lines="$FIX/$(echo "$endpoint" | tr / _).lines"
touch "$lines"
if [ "$method" = GET ]; then
  printf '['; paste -sd, "$lines"; printf ']'
  exit 0
fi
id=$(( $(wc -l < "$lines") + 100 ))
printf '{{"id":%s,"key":"%s","title":"%s"}}\n' "$id" "$key" "$title" >> "$lines"
printf '{{"id":%s,"key":"%s","title":"%s"}}' "$id" "$key" "$title"
"#,
            fix = fix.display()
        ),
    );
    path
}
