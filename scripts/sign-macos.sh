#!/usr/bin/env bash
# Signs a cargo-built `cy` the way the nix build does (nix/package.nix): ad hoc (no Apple
# Developer identity), with the hardened runtime, linked only against system libraries. Then it
# checks the result the same way, and asks the signed `cy` to check itself.
#
# Without this signature `cy keychain migrate|trust`, `cy bind add|remove` and `cy exec` refuse
# to run, because any program running as you could inject code into `cy` and read the Keychain
# root.
#
# Usage:
#   scripts/sign-macos.sh          build with `cargo build --release`, then sign target/release/cy
#   scripts/sign-macos.sh <cy>     sign an existing cy binary in place (no build)
#
# macOS only. Uses Apple's /usr/bin/codesign, and otool and install_name_tool from the Xcode
# command line tools. Set CARGO to use another cargo.
set -euo pipefail

die() {
  echo "sign-macos: $*" >&2
  exit 1
}

usage() {
  sed -n '2,/^set -euo/{/^set -euo/d;s/^# \{0,1\}//;p;}' "${BASH_SOURCE[0]}"
}

case "${1:-}" in
  -h | --help)
    usage
    exit 0
    ;;
esac
[ $# -le 1 ] || {
  usage >&2
  exit 2
}

[ "$(uname -s)" = Darwin ] || die "macOS only: the hardened runtime is a macOS code-signing flag"
codesign=/usr/bin/codesign
[ -x "$codesign" ] || die "$codesign is missing"
for tool in otool install_name_tool; do
  command -v "$tool" >/dev/null || die "$tool is missing; install the Xcode command line tools (xcode-select --install)"
done

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
if [ $# -eq 1 ]; then
  cy=$1
else
  (cd "$root" && "${CARGO:-cargo}" build --release --locked --package cylinder --bin cy)
  target=${CARGO_TARGET_DIR:-$root/target}
  case $target in
    /*) ;;
    *) target=$root/$target ;;
  esac
  cy=$target/release/cy
fi
[ -f "$cy" ] || die "$cy does not exist (pass the built cy's path)"

# Library validation (part of the hardened runtime) refuses every dylib that is not part of
# the system: an ad-hoc signature has no Team ID to match. libiconv is the one library Rust's
# std pulls in; re-point a non-system copy (from nix or Homebrew) to the system one, which has
# the same compatibility version, and refuse anything else.
deps() {
  otool -L "$cy" | tail -n +2 | awk '{print $1}'
}
for dylib in $(deps); do
  case $dylib in
    /usr/lib/* | /System/*) ;;
    */libiconv.2.dylib)
      echo "re-pointing $dylib to /usr/lib/libiconv.2.dylib"
      install_name_tool -change "$dylib" /usr/lib/libiconv.2.dylib "$cy" 2>/dev/null
      ;;
    *) die "cy links $dylib, which library validation refuses under the hardened runtime; build with Apple's linker so cy links only /usr/lib and /System libraries" ;;
  esac
done
if deps | grep -Ev '^(/usr/lib/|/System/)' >/dev/null; then
  die "cy still links a library outside /usr/lib and /System"
fi

# Ad hoc, hardened runtime, no entitlements (so no get-task-allow): what `rcodesign sign
# --code-signature-flags runtime` gives the nix build.
"$codesign" --force --sign - --options runtime --identifier cy "$cy"

# The checks: a valid signature, ad hoc, the runtime flag, no entitlement that re-opens
# injection or debugging.
"$codesign" --verify --strict "$cy" || die "the new signature does not verify"
info=$("$codesign" -dvvv "$cy" 2>&1)
grep -q '^Signature=adhoc$' <<<"$info" || die "the signature is not ad hoc: $info"
grep -Eq '^CodeDirectory .*flags=0x[0-9a-f]+\(([a-z-]+,)*runtime(,[a-z-]+)*\)' <<<"$info" ||
  die "the signature lacks the runtime flag: $info"
entitlements=$("$codesign" -d --entitlements - "$cy" 2>/dev/null || true)
if grep -Eq 'get-task-allow|allow-dyld-environment-variables|disable-library-validation' <<<"$entitlements"; then
  die "the signature carries an entitlement that undoes the hardened runtime: $entitlements"
fi

# The signed cy must start (library validation passes) and see itself hardened.
"$cy" --version >/dev/null || die "the signed cy does not start (library validation?)"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
report=$(CYLINDER_STATE_DIR=$scratch/state CYLINDER_CONFIG_DIR=$scratch/config "$cy" doctor --offline 2>&1 || true)
grep -q '^cy: hardened ' <<<"$report" || die "the signed cy does not see itself hardened: $report"

cdhash=$(sed -n 's/^CDHash=//p' <<<"$info")
cat <<EOF
signed: $cy
cdhash: $cdhash
This cy runs with the hardened runtime. Install a copy where you run cy from, for example:
  install -m 0755 "$cy" ~/.local/bin/cy
Every build has a new cdhash: after replacing the cy that holds the Keychain root, run
\`cy keychain trust\` once on a terminal.
EOF
