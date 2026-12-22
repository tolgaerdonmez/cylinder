#!/usr/bin/env bash
# Runs ApproverCore against the real `cy` and `cy-hub`: pairs through `cy device pair --json`,
# approves, denies, ends a grant and removes the device. Not part of test.sh or CI, because it needs
# the two programs.
#
#   apps/scripts/real-hub.sh                 build them from this checkout (cargo build)
#   apps/scripts/real-hub.sh --bin <folder>  use the `cy` and `cy-hub` in this folder
#
# Everything lives in a temporary folder: the state, the config, the home folder and the hub. The
# owner key is a file sealed with a made-up passphrase and the device has software keys, so nothing
# asks for Touch ID or opens a Keychain.
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

BIN=
case ${1:-} in
  '') ;;
  --bin) BIN=$(cd "${2:?--bin needs a folder}" && pwd) ;;
  -h | --help) sed -n '2,13s/^# \{0,1\}//p' "$0"; exit 0 ;;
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
cleanup() {
  [ -z "$HUB" ] || kill "$HUB" 2>/dev/null || true
  [ -z "$HUB" ] || wait "$HUB" 2>/dev/null || true
  rm -rf "$T"
}
trap cleanup EXIT
mkdir -m 700 "$T/state" "$T/config" "$T/home" "$T/ws"
(umask 077 && echo "correct horse battery staple" >"$T/pass")

cat >"$T/config/cylinder.toml" <<TOML
box = "mac"

[identity]
name = "Ada Dev"
email = "ada@example.com"

[workspace]
root = "$T/ws"
cy = "$BIN/cy"

[profiles.deployer]
capabilities = ["deploy:web#run"]
TOML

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
  CYLINDER_STATE_DIR="$T/state" CYLINDER_CONFIG_DIR="$T/config" "$BIN/cy" "\$@"
SH
chmod 755 "$T/cy"

say "starting the hub in $T"
env -i HOME="$T/home" PATH=/usr/bin:/bin "$BIN/cy-hub" serve --listen 127.0.0.1:0 --socket "$T/hub.sock" \
  --dir "$T/hub" --local-box mac --cy "$T/cy" >"$T/hub.log" 2>&1 &
HUB=$!
for _ in $(seq 100); do
  [ -S "$T/hub.sock" ] && break
  kill -0 "$HUB" 2>/dev/null || { cat "$T/hub.log" >&2; die "the hub ended"; }
  sleep 0.1
done
[ -S "$T/hub.sock" ] || die "the hub did not start"

"$T/cy" secret owner-key init >/dev/null
"$T/cy" approvals init --hub-url "unix:$T/hub.sock"

say "ApproverCore against the real hub"
APPROVER_REAL_HUB="$T" swift test --package-path "$PACKAGE" --filter RealHubTests || {
  cat "$T/hub.log" >&2
  die "the run failed"
}
say "ok"
