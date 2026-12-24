#!/usr/bin/env bash
# Runs ApproverCore against the real `cy` and `cy-hub`: pairs through `cy device pair --json`,
# approves, denies, ends a grant and removes the device. When this cy knows scopes, a running job also
# asks for more, for one run and until it ends, and once behind a hub without scopes. Not part of
# test.sh or CI, because it needs the two programs. An orchestrator decides too, a request is approved
# in part, and answers are held and taken back, when this cy lets them. A hub that can push does, to
# a stand-in for Apple on this Mac (`cy-hub dev apns`) with a key made for the run: nothing goes to Apple.
#
#   apps/scripts/real-hub.sh                 build them from this checkout (cargo build)
#   apps/scripts/real-hub.sh --bin <folder>  use the `cy` and `cy-hub` in this folder
#
# Everything lives in a temporary folder: the state, the config, the home folder and the hub. The
# owner key is a file sealed with a made-up passphrase and the device has software keys, so nothing
# asks for Touch ID or opens a Keychain. GitHub is a stand-in on this Mac that knows two repositories.
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

BIN=
case ${1:-} in
  '') ;;
  --bin) BIN=$(cd "${2:?--bin needs a folder}" && pwd) ;;
  -h | --help) sed -n '2,18s/^# \{0,1\}//p' "$0"; exit 0 ;;
  *) die "unknown option '$1': --bin <folder>" ;;
esac
if [ -z "$BIN" ]; then
  say "building cy and cy-hub"
  (cd "$APPS/.." && cargo build --quiet --bin cy && cargo build --quiet --package cylinder-hub)
  BIN=$(cd "$APPS/../target/debug" && pwd)
fi
[ -x "$BIN/cy" ] && [ -x "$BIN/cy-hub" ] || die "no cy and cy-hub in $BIN"

# Short, because the path of a Unix socket has a limit of 104 bytes.
T=$(cd "$(mktemp -d /tmp/cy-real.XXXXXX)" && pwd -P)
HUB=
GITHUB=
APPLE=
cleanup() {
  [ -z "$APPLE" ] || kill "$APPLE" 2>/dev/null || true
  [ -z "$GITHUB" ] || kill "$GITHUB" 2>/dev/null || true
  [ -z "$HUB" ] || kill "$HUB" 2>/dev/null || true
  [ -z "$HUB" ] || wait "$HUB" 2>/dev/null || true
  rm -rf "$T"
}
trap cleanup EXIT
mkdir -m 700 "$T/state" "$T/config" "$T/home" "$T/ws"
(umask 077 && echo "correct horse battery staple" >"$T/pass")

# All that cylinder asks GitHub here: whether the App is installed on a repository, and a token of it.
cat >"$T/github.py" <<'PY'
import http.server, json, re, time


class GitHub(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        known = re.fullmatch(r"/repos/acme/(app|lib)/installation", self.path)
        # A box offers a part only when the App itself can give all of it.
        may = {"contents": "write", "issues": "write", "pull_requests": "write", "metadata": "read"}
        found = {"id": 11, "account": {"id": 1001, "login": "acme"}, "permissions": may}
        answer = found if known else {"message": "Not Found"}
        self.reply(200 if known else 404, answer)

    def do_POST(self):
        wish = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        if self.path != "/app/installations/11/access_tokens":
            return self.reply(404, {"message": "Not Found"})
        until = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 3600))
        may = wish.get("permissions", {})
        self.reply(201, {"token": "ghs_fakeAPP0001abcdefghij", "expires_at": until, "permissions": may})

    def do_DELETE(self):
        self.reply(204, None)

    def reply(self, status, answer):
        body = b"" if answer is None else json.dumps(answer).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), GitHub)
print(server.server_port, flush=True)
server.serve_forever()
PY
python3 -I "$T/github.py" >"$T/github.port" 2>/dev/null &
GITHUB=$!
for _ in $(seq 100); do
  [ -s "$T/github.port" ] && break
  sleep 0.1
done
[ -s "$T/github.port" ] || die "the stand-in for GitHub did not start"
URL="http://127.0.0.1:$(cat "$T/github.port")"

cat >"$T/config/cylinder.toml" <<TOML
box = "mac"

[identity]
name = "Ada Dev"
email = "ada@example.com"

[workspace]
root = "$T/ws"
cy = "$BIN/cy"

[plugins.github-app.config]
mode = "user"
api_url = "$URL"
web_url = "$URL"
owner = "ada"

[plugins.github-app.config.accounts]
acme = 1001

[profiles.deployer]
capabilities = ["k8s:web#deploy"]
TOML
# Long enough to take an answer back on a busy Mac, short enough to wait for its end.
HOLD=0
if "$BIN/cy-hub" dev device --help 2>/dev/null | grep -q undo; then
  HOLD=1
  printf '\n[grants]\nhold = "3s"\n' >>"$T/config/cylinder.toml"
else
  say "with this cy an answer counts at once: that part is left out"
fi

# The `cy` that the app and the hub start: this box and nothing of the caller's environment. The
# owner's passphrase goes in where a person would answer the prompt.
cat >"$T/cy" <<SH
#!/bin/sh
case "\$1 \$2" in
  "device pair" | "device remove" | "approvals init" | "secret owner-key")
    first=\$1 second=\$2
    shift 2
    if [ "\$first" = secret ]; then
      set -- secret owner-key init --passphrase-file "$T/pass"
    else
      set -- "\$first" "\$second" --passphrase-file "$T/pass" "\$@"
    fi
    ;;
esac
exec env -i HOME="$T/home" TMPDIR="$T" PATH=/usr/bin:/bin CYLINDER_NO_TTY=1 \\
  \${CYLINDER_GRANT:+CYLINDER_GRANT="\$CYLINDER_GRANT"} \\
  CYLINDER_STATE_DIR="$T/state" CYLINDER_CONFIG_DIR="$T/config" "$BIN/cy" "\$@"
SH
# `job <grant> …` is cy inside that grant's workspace. `credential <grant> <repository>` is what git
# gets there.
cat >"$T/job" <<SH
#!/bin/sh
CYLINDER_GRANT=\$1
export CYLINDER_GRANT
shift
exec "$T/cy" "\$@"
SH
cat >"$T/credential" <<SH
#!/bin/sh
printf 'protocol=http\\nhost=${URL#http://}\\npath=%s.git\\n' "\$2" | "$T/cy" git-credential get --grant "\$1"
SH
chmod 755 "$T/cy" "$T/job" "$T/credential"

# An App and a user token, all made up.
openssl genrsa -out "$T/app.pem" 2048 2>/dev/null
cat >"$T/app.json" <<JSON
{"id": 77, "slug": "dev-mac", "client_id": "Iv1fake", "client_secret": "fake-client-secret-0123456789abcdef", "html_url": "$URL/apps/dev-mac"}
JSON
cat >"$T/user.json" <<JSON
{"access_token": "ghu_fakeUSER0001abcdefghij", "expires_in": 28800, "refresh_token": "ghr_fakeREFRESH0001abcdefghij", "refresh_token_expires_in": 15811200, "token_type": "bearer", "scope": "", "obtained_at": $(date +%s)}
JSON
"$T/cy" github import --box mac --metadata "$T/app.json" --key "$T/app.pem" --user-token "$T/user.json" >/dev/null

# Its first line says how to reach it, each further one is a push it took.
push=()
if "$BIN/cy-hub" serve --help | grep -q -- --push-team; then
  "$BIN/cy-hub" dev apns --dir "$T/apple" >"$T/pushes" 2>/dev/null &
  APPLE=$!
  for _ in $(seq 100); do
    [ -s "$T/pushes" ] && break
    sleep 0.1
  done
  [ -s "$T/pushes" ] || die "the stand-in for Apple did not start"
  about() { head -1 "$T/pushes" | plutil -extract "$1" raw -o - -; }
  push=(--push-team "$(about team)" --push-sandbox-key "$(about key)" --push-server "$(about server)")
else
  say "this hub cannot push: that part is left out"
fi

say "starting the hub in $T"
env -i HOME="$T/home" PATH=/usr/bin:/bin "$BIN/cy-hub" serve --listen 127.0.0.1:0 --socket "$T/hub.sock" \
  --dir "$T/hub" --local-box mac --cy "$T/cy" ${push[@]+"${push[@]}"} >"$T/hub.log" 2>&1 &
HUB=$!
for _ in $(seq 100); do
  [ -S "$T/hub.sock" ] && break
  kill -0 "$HUB" 2>/dev/null || { cat "$T/hub.log" >&2; die "the hub ended"; }
  sleep 0.1
done
[ -S "$T/hub.sock" ] || die "the hub did not start"

"$T/cy" secret owner-key init >/dev/null
"$T/cy" approvals init --hub-url "unix:$T/hub.sock"

SCOPES=0
if "$T/cy" approve --help | grep -q -- --scope; then SCOPES=1; else say "this cy knows no scopes: that part is left out"; fi
PARTIAL=0
if "$T/cy" approve --help | grep -q -- --only; then PARTIAL=1; else say "this cy takes all or nothing: that part is left out"; fi
ORCHESTRATOR=0
if "$T/cy" approve --help | grep -q -- --reason; then ORCHESTRATOR=1; else say "with this cy only the owner decides: that part is left out"; fi

say "ApproverCore against the real hub"
APPROVER_REAL_HUB="$T" APPROVER_REAL_PUSH="${#push[@]}" APPROVER_REAL_SCOPES="$SCOPES" APPROVER_REAL_PARTIAL="$PARTIAL" APPROVER_REAL_ORCHESTRATOR="$ORCHESTRATOR" \
  APPROVER_REAL_HOLD="$HOLD" \
  swift test --package-path "$PACKAGE" --filter RealHubTests || {
  cat "$T/hub.log" >&2
  die "the run failed"
}
say "ok"
