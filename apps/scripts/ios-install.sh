#!/usr/bin/env bash
# Builds the iPhone app for the iPhone of apps/Signing.local.xcconfig, installs it and starts it.
# Without a mode it takes APPROVER_SIGN_MODE of that file.
#
#   apps/scripts/ios-install.sh [--dry-run] [personal|team|release]
#
#   personal  a free personal team: the app stops after 7 days, and there is no push
#   team      development signing in a paid team
#   release   Ad Hoc distribution: the build to rely on, because it cannot be debugged
#
# --dry-run prints the steps and what may need you, and changes nothing. Exits 3 when you have to
# act: the message names the step.
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
# shellcheck source=signing.sh
. "$(dirname "${BASH_SOURCE[0]}")/signing.sh"

mode=
for argument in "$@"; do
  case $argument in
    --dry-run) DRY_RUN=1 ;;
    -*) die "unknown option $argument" ;;
    *) mode=$argument ;;
  esac
done
require_local_config
mode=${mode:-$(config APPROVER_SIGN_MODE)}
known_mode "$mode"
[ "$mode" != adhoc ] || die "an iPhone runs no ad hoc app: use personal, team or release"
require_team
# Not inside a command substitution of another command, or its stop would be lost.
device=$(require_device)

run "$APPS/scripts/gen.sh"
may_need_you "sign in to Xcode with the Apple account (Settings > Accounts)"
may_need_you "register the iPhone in the team, and allow a certificate and a profile"
if [ "$mode" = release ]; then
  build_exported ApproverIOS release-testing 'generic/platform=iOS'
  run ditto -x -k "$BUILD/release/ApproverIOS.ipa" "$BUILD/release/ipa"
  app=$BUILD/release/ipa/Payload/ApproverIOS.app
  run "$APPS/scripts/check-bundle.sh" "$app"
else
  build_signed ApproverIOS "$mode" 'generic/platform=iOS'
  app=$BUILD/DerivedData-signed/Build/Products/Release-iphoneos/ApproverIOS.app
  run "$APPS/scripts/check-bundle.sh" --allow-debugging "$app"
fi

say "install on the iPhone"
may_need_you "connect the iPhone, unlock it, tap Trust, and turn on Developer Mode"
logged ios-install xcrun devicectl device install app --device "$device" "$app"
say "start it"
may_need_you "keep the iPhone unlocked"
[ "$mode" != personal ] ||
  may_need_you "trust the developer on the iPhone: Settings > General > VPN & Device Management"
logged ios-launch xcrun devicectl device process launch --device "$device" \
  "$(config APPROVER_BUNDLE_PREFIX).approver"

[ -n "$DRY_RUN" ] || say "the app runs on the iPhone"
if [ "$mode" != release ]; then
  cat <<'NOTE'

Note: this build is signed for development, so it can be debugged from the paired Mac, where your
agents run. Use it to try the app. The build to rely on is made in `release` mode:
  apps/scripts/ios-install.sh release
NOTE
fi
[ "$mode" != personal ] || say "a personal team: the app stops after 7 days; installing it again keeps its keys"
