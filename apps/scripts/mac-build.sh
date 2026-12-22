#!/usr/bin/env bash
# Builds and signs the Mac app, checks the result with check-bundle.sh and leaves it at
# apps/build/ApproverMac.app. Without a mode it takes APPROVER_SIGN_MODE of
# apps/Signing.local.xcconfig, and adhoc without that file.
#
#   apps/scripts/mac-build.sh [--dry-run] [--cloud-certificate] [adhoc|personal|team|release]
#
#   adhoc     no Apple account
#   personal  a free personal team
#   team      development signing in a paid team
#   release   Developer ID, notarized; the only mode that needs that certificate
#
# --cloud-certificate: the Developer ID certificate is a cloud-managed one, so it is not in the
# login keychain. --dry-run prints the steps and changes nothing. Exits 3 when you have to act.
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
# shellcheck source=signing.sh
. "$(dirname "${BASH_SOURCE[0]}")/signing.sh"

mode=
cloud=
for argument in "$@"; do
  case $argument in
    --dry-run) DRY_RUN=1 ;;
    --cloud-certificate) cloud=1 ;;
    -*) die "unknown option $argument" ;;
    *) mode=$argument ;;
  esac
done
mode=${mode:-$(config APPROVER_SIGN_MODE adhoc)}
known_mode "$mode"
[ "$mode" = adhoc ] || require_team
if [ "$mode" = release ]; then
  [ -n "$cloud" ] || has_certificate "Developer ID Application" || owner_step \
    "a \"Developer ID Application\" certificate of the team in the login keychain. The Account Holder creates it (apps/docs/signing.md). With a cloud-managed one add --cloud-certificate. Every other mode works without it"
  profile=$(config APPROVER_NOTARY_PROFILE)
  [ -n "$profile" ] || owner_step \
    "run 'xcrun notarytool store-credentials <name>' and set APPROVER_NOTARY_PROFILE to that name in apps/Signing.local.xcconfig"
fi

# A failed build leaves no older app behind that could be taken for the new one.
run rm -rf "${BUILD:?}/ApproverMac.app"
run "$APPS/scripts/gen.sh"
if [ "$mode" = release ]; then
  build_exported ApproverMac developer-id 'generic/platform=macOS'
  built=$BUILD/release/ApproverMac.app
else
  [ "$mode" = adhoc ] || may_need_you "sign in to Xcode, allow a development certificate and profile, register this Mac in the team"
  build_signed ApproverMac "$mode" "platform=macOS,arch=$(uname -m)"
  built=$BUILD/DerivedData-signed/Build/Products/Release/ApproverMac.app
fi
say "check the signature"
run "$APPS/scripts/check-bundle.sh" "$built"

if [ "$mode" = release ]; then
  say "notarize (Apple's service, usually some minutes)"
  zip=$BUILD/release/ApproverMac.zip
  run ditto -c -k --keepParent "$built" "$zip"
  logged notarize xcrun notarytool submit "$zip" --keychain-profile "$profile" --wait --output-format json
  # The command can end well for an app that was refused.
  if [ -z "$DRY_RUN" ] && ! grep -Eq '"status" *: *"Accepted"' "$BUILD/logs/notarize.log"; then
    die "Apple did not accept the app; see $BUILD/logs/notarize.log and 'xcrun notarytool log'"
  fi
  run xcrun stapler staple -q "$built"
  run xcrun stapler validate -q "$built"
  run spctl --assess --type execute "$built"
fi
run ditto "$built" "$BUILD/ApproverMac.app"
[ -n "$DRY_RUN" ] || say "built apps/build/ApproverMac.app ($mode)"
[ "$mode" != adhoc ] || say "an ad hoc build cannot read the keys of another build: after an update, pair again"
