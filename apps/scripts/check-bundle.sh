#!/usr/bin/env bash
# Checks a built app: what its Info.plist must and must not have, that a Mac app is hardened, and
# that no entitlement lets another program into it.
#
#   apps/scripts/check-bundle.sh [--plist-only] [--allow-debugging] <app>…
#   apps/scripts/check-bundle.sh --self-test
#
# --plist-only        an unsigned build
# --allow-debugging   an iPhone app with development signing, which always can be debugged. Never
#                     for a Mac app.
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

# Keep in step with BackendChoice.openings of ApprovalKeys: the app refuses to work with them.
forbidden=(
  com.apple.security.get-task-allow
  com.apple.security.cs.allow-dyld-environment-variables
  com.apple.security.cs.disable-library-validation
  com.apple.security.cs.disable-executable-page-protection
  com.apple.security.cs.allow-unsigned-executable-memory
  com.apple.security.cs.allow-jit
)

plist_only=
allow_debugging=
bad=0

fault() {
  printf '%s: %s\n' "$app" "$1" >&2
  bad=1
}

# A value of a property list, empty when it is not there.
value() {
  # PlistBuddy would offer to create an empty file.
  [ -s "$1" ] || return 0
  /usr/libexec/PlistBuddy -c "Print :$2" "$1" 2>/dev/null || true
}

check_plist() {
  local plist=$1 key modes
  plutil -lint -s "$plist" >/dev/null 2>&1 || { fault "no readable Info.plist"; return; }
  for key in CFBundleIdentifier CFBundleExecutable ApproverKeychainService ApproverKeychainGroup; do
    # shellcheck disable=SC2016 # a build variable, not the shell's
    case $(value "$plist" "$key") in
      '' | *'$('*) fault "Info.plist: $key is empty or not filled in" ;;
    esac
  done
  grep -q 'cylinder-approver' <<<"$(value "$plist" CFBundleURLTypes)" ||
    fault "Info.plist: no cylinder-approver links"
  # Every address is https, a socket or loopback, and nothing is discovered (approver-connectivity).
  for key in NSAppTransportSecurity NSLocalNetworkUsageDescription NSBonjourServices; do
    [ -z "$(value "$plist" "$key")" ] || fault "Info.plist: $key must not be there"
  done
  [ -n "$ios" ] || return 0
  for key in NSFaceIDUsageDescription NSCameraUsageDescription ApproverAppGroup; do
    [ -n "$(value "$plist" "$key")" ] || fault "Info.plist: $key is missing"
  done
  modes=$(value "$plist" UIBackgroundModes)
  grep -qw fetch <<<"$modes" || fault "Info.plist: no background fetch"
  [ "$(value "$plist" ApproverPush)" != YES ] || check_push_parts
  for key in audio location voip; do
    ! grep -qw "$key" <<<"$modes" || fault "Info.plist: background mode $key"
  done
}

# A build with push needs the extension that gives a push its text, and may be woken by one.
check_push_parts() {
  local extension=$app/PlugIns/ApproverNotificationService.appex/Info.plist
  grep -qw remote-notification <<<"$modes" || fault "Info.plist: push, but no background mode for it"
  [ -s "$extension" ] || { fault "push, but no notification service extension (run gen.sh)"; return; }
  [ "$(value "$extension" NSExtension:NSExtensionPointIdentifier)" = com.apple.usernotifications.service ] ||
    fault "the notification service extension is not one"
}

# The app itself, signed. Apple's sandbox takes only pushes for apps that can be debugged, and the
# other way round, so the hub would have the wrong one of its two keys.
check_push_signature() {
  local wanted=production
  [ -z "$allow_debugging" ] || wanted=development
  [ "$(value "$1" aps-environment)" = "$wanted" ] ||
    fault "push, but the signature does not say aps-environment $wanted"
}

# One program or library inside the app.
check_code() {
  local code=$1 name=$2 info key group entitlements=$tmp/entitlements.plist
  info=$(codesign -dvv "$code" 2>&1) || { fault "$name: not signed"; return; }
  codesign -d --entitlements - --xml "$code" >"$entitlements" 2>/dev/null || true
  if [ -s "$entitlements" ]; then
    plutil -lint -s "$entitlements" >/dev/null 2>&1 || fault "$name: entitlements that cannot be read"
    # The iPhone's name for the first one has no prefix.
    for key in "${forbidden[@]}" get-task-allow; do
      grep -qF "<key>$key</key>" "$entitlements" || continue
      if [ "$key" = get-task-allow ] && [ -n "$ios" ] && [ -n "$allow_debugging" ]; then continue; fi
      fault "$name: carries the entitlement $key"
    done
  fi
  case $code in *.framework | *.dylib) return ;; esac
  if [ -z "$ios" ]; then
    grep -Eq '^CodeDirectory .*flags=0x[0-9a-f]+\(([a-z-]+,)*runtime(,[a-z-]+)*\)' <<<"$info" ||
      fault "$name: signed without the hardened runtime"
  fi
  if [ -n "$ios" ] && [ "$code" = "$app" ] && [ "$(value "$plist" ApproverPush)" = YES ]; then
    check_push_signature "$entitlements"
  fi
  group=$(value "$entitlements" keychain-access-groups)
  if [ -n "$group" ]; then
    # macOS does not start such an app.
    ! grep -q '^Signature=adhoc$' <<<"$info" || fault "$name: an ad hoc signature with a keychain group"
    grep -qwF -- "$(value "$plist" ApproverKeychainGroup)" <<<"$group" ||
      fault "$name: the keychain group of the signature is not the one of Info.plist"
  elif [ -n "$ios" ]; then
    fault "$name: no keychain group in the signature"
  fi
}

check_app() {
  local app=${1%/} ios='' plist nested
  [ -d "$app" ] || { fault "no such app"; return; }
  if [ -f "$app/Contents/Info.plist" ]; then
    plist=$app/Contents/Info.plist
  else
    plist=$app/Info.plist
    ios=1
  fi
  check_plist "$plist"
  [ -z "$plist_only" ] || return 0
  codesign --verify --deep --strict "$app" 2>/dev/null || fault "the signature does not verify"
  check_code "$app" "$(basename "$app")"
  while IFS= read -r nested; do
    check_code "$nested" "${nested#"$app"/}"
  done < <(find "$app" -mindepth 1 \
    \( -name '*.appex' -o -name '*.xpc' -o -name '*.app' -o -name '*.framework' -o -name '*.dylib' \))
}

# --- self-test: small apps made in a temporary folder, signed ad hoc ---

# fill_app <folder>: an unsigned app with a program that does nothing.
fill_app() {
  local contents=$1/Contents
  mkdir -p "$contents/MacOS"
  cp "$tmp/program" "$contents/MacOS/Test"
  cat >"$contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleIdentifier</key><string>com.example.approver.mac</string>
	<key>CFBundleExecutable</key><string>Test</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>ApproverKeychainService</key><string>com.example.approver</string>
	<key>ApproverKeychainGroup</key><string>com.example.approver</string>
	<key>CFBundleURLTypes</key>
	<array><dict><key>CFBundleURLSchemes</key><array><string>cylinder-approver</string></array></dict></array>
</dict>
</plist>
PLIST
}

# A new app for each case, in a folder of its own. Sets $test_app.
cases=0
new_app() {
  cases=$((cases + 1))
  test_app=$tmp/$cases/Test.app
  fill_app "$test_app"
}

# sign <app> <codesign flags> [entitlements]
sign() {
  local code=$1 flags=$2 options=()
  if [ -n "${3:-}" ]; then
    printf '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>%s</dict></plist>' "$3" >"$tmp/e.plist"
    options=(--entitlements "$tmp/e.plist")
  fi
  codesign --force --sign - --options "$flags" ${options[@]+"${options[@]}"} "$code" 2>/dev/null ||
    die "self-test: cannot sign $code"
}

# The app has to be refused, with this in the message.
expect_fault() {
  bad=0
  check_app "$test_app" 2>"$tmp/output"
  if [ "$bad" = 0 ] || ! grep -qF -- "$1" "$tmp/output"; then
    die "self-test: not found: $1 (got: $(cat "$tmp/output"))"
  fi
  bad=0
}

expect_pass() {
  bad=0
  check_app "$test_app"
  [ "$bad" = 0 ] || die "self-test: a good app was refused"
}

self_test() {
  local key debuggable='<key>com.apple.security.get-task-allow</key><true/>'
  printf 'int main(void) { return 0; }\n' | xcrun clang -x c -o "$tmp/program" - || die "self-test: no compiler"

  new_app
  expect_fault "does not verify"
  sign "$test_app" runtime
  expect_pass
  sign "$test_app" library
  expect_fault "without the hardened runtime"
  for key in "${forbidden[@]}"; do
    sign "$test_app" runtime "<key>$key</key><true/>"
    expect_fault "$key"
  done
  # The iPhone's exception does not reach a Mac app.
  allow_debugging=1
  sign "$test_app" runtime "$debuggable"
  expect_fault "get-task-allow"
  allow_debugging=
  sign "$test_app" runtime '<key>keychain-access-groups</key><array><string>other</string></array>'
  expect_fault "is not the one of Info.plist"
  expect_fault "ad hoc signature with a keychain group"

  # A helper inside the app is held to the same rules.
  new_app
  fill_app "$test_app/Contents/XPCServices/Helper.xpc"
  sign "$test_app/Contents/XPCServices/Helper.xpc" library
  sign "$test_app" runtime
  expect_fault "Helper.xpc: signed without the hardened runtime"

  new_app
  sign "$test_app" runtime
  printf ' ' >>"$test_app/Contents/Info.plist"
  expect_fault "does not verify"

  new_app
  plutil -insert NSAppTransportSecurity -json '{"NSAllowsArbitraryLoads": true}' "$test_app/Contents/Info.plist"
  sign "$test_app" runtime
  expect_fault "NSAppTransportSecurity"
  new_app
  # shellcheck disable=SC2016 # a build variable, not the shell's
  plutil -replace ApproverKeychainGroup -string '$(APPROVER_KEYCHAIN_GROUP)' "$test_app/Contents/Info.plist"
  sign "$test_app" runtime
  expect_fault "ApproverKeychainGroup"

  # An iPhone app has its Info.plist at the top.
  new_app
  mv "$test_app/Contents/Info.plist" "$test_app/Info.plist"
  plist_only=1
  expect_fault "NSCameraUsageDescription"
  for key in NSFaceIDUsageDescription NSCameraUsageDescription ApproverAppGroup; do
    plutil -insert "$key" -string text "$test_app/Info.plist"
  done
  expect_fault "no background fetch"
  plutil -insert UIBackgroundModes -json '["fetch"]' "$test_app/Info.plist"
  expect_pass
  plutil -replace UIBackgroundModes -json '["fetch", "audio"]' "$test_app/Info.plist"
  expect_fault "background mode audio"

  # Push: its parts, then its signature.
  plutil -replace UIBackgroundModes -json '["fetch"]' "$test_app/Info.plist"
  plutil -insert ApproverPush -string NO "$test_app/Info.plist"
  expect_pass
  plutil -replace ApproverPush -string YES "$test_app/Info.plist"
  expect_fault "no background mode for it"
  plutil -replace UIBackgroundModes -json '["fetch", "remote-notification"]' "$test_app/Info.plist"
  expect_fault "no notification service extension"
  mkdir -p "$test_app/PlugIns/ApproverNotificationService.appex"
  plutil -create xml1 "$test_app/PlugIns/ApproverNotificationService.appex/Info.plist"
  expect_fault "is not one"
  plutil -insert NSExtension -json '{"NSExtensionPointIdentifier": "com.apple.usernotifications.service"}' \
    "$test_app/PlugIns/ApproverNotificationService.appex/Info.plist"
  expect_pass
  plist_only=
  ios=1 app=$test_app
  for key in development production; do
    printf '<plist version="1.0"><dict><key>aps-environment</key><string>%s</string></dict></plist>' "$key" >"$tmp/push.plist"
    bad=0 allow_debugging=
    [ "$key" = production ] || allow_debugging=1
    check_push_signature "$tmp/push.plist"
    [ "$bad" = 0 ] || die "self-test: aps-environment $key was refused"
    if [ -n "$allow_debugging" ]; then allow_debugging=; else allow_debugging=1; fi
    check_push_signature "$tmp/push.plist" 2>/dev/null
    [ "$bad" = 1 ] || die "self-test: aps-environment $key was taken for the other one"
  done
  bad=0 allow_debugging=
}

tmp=$(mktemp -d)
trap 'rm -rf "${tmp:?}"' EXIT

if [ "${1:-}" = --self-test ]; then
  self_test
  exit 0
fi
apps=()
for argument in "$@"; do
  case $argument in
    --plist-only) plist_only=1 ;;
    --allow-debugging) allow_debugging=1 ;;
    -*) die "unknown option $argument" ;;
    *) apps+=("$argument") ;;
  esac
done
[ "${#apps[@]}" -gt 0 ] || die "name a built app"
for built in "${apps[@]}"; do check_app "$built"; done
[ "$bad" = 0 ] || die "do not install this build"
say "bundle ok"
