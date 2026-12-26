#!/usr/bin/env bash
# Build the shipped Mac identity as a universal app and package a stapled DMG.
set -euo pipefail

version=${1:?usage: build-app.sh <version> <work-directory> <release-directory>}
work=${2:?missing work directory}
release=${3:?missing release directory}
identity=${CYLINDER_SIGN_IDENTITY:?missing Developer ID Application identity}
keychain=${CYLINDER_SIGN_KEYCHAIN:?missing signing keychain}
team=5J34WDGQ2N
prefix=com.tolgaerdonmez.cylinder
group="$team.$prefix.approver"

mkdir -p "$work/products" "$work/disk"
(cd apps && APPROVER_PUSH_ENABLED=false xcodegen generate --quiet)
xcodebuild build -project apps/CylinderApprover.xcodeproj -scheme ApproverMac -configuration Release \
  -derivedDataPath "$work/derived-data" \
  -sdk macosx "ARCHS=arm64 x86_64" ONLY_ACTIVE_ARCH=NO CODE_SIGNING_ALLOWED=NO \
  "APPROVER_BUNDLE_PREFIX=$prefix" "APPROVER_KEYCHAIN_GROUP=$group" \
  "CONFIGURATION_BUILD_DIR=$work/products" >"$work/xcodebuild.log" 2>&1 || {
    cat "$work/xcodebuild.log"
    exit 1
  }
app="$work/disk/Cylinder.app"
ditto "$work/products/ApproverMac.app" "$app"
test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")" = "$version"
test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist")" = "$prefix.approver.mac"
test "$(/usr/libexec/PlistBuddy -c 'Print :ApproverKeychainGroup' "$app/Contents/Info.plist")" = "$group"
exec_name=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Contents/Info.plist")
archs=$(lipo -archs "$app/Contents/MacOS/$exec_name")
for arch in arm64 x86_64; do
  case " $archs " in *" $arch "*) ;; *) echo "missing architecture $arch in $exec_name (have: $archs)" >&2; exit 1 ;; esac
done

# The Mac target currently links Swift packages statically. Assert that there
# are no additional Mach-O members requiring their own signing step.
while IFS= read -r -d '' member; do
  if [[ "$member" != "$app/Contents/MacOS/$exec_name" ]] && file -b "$member" | grep -q 'Mach-O'; then
    echo "Unexpected nested Mach-O: $member" >&2
    exit 1
  fi
done < <(find "$app" -type f -print0)
cat >"$work/entitlements.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>com.apple.application-identifier</key><string>$team.$prefix.approver.mac</string>
  <key>com.apple.developer.team-identifier</key><string>$team</string>
  <key>keychain-access-groups</key><array><string>$group</string></array>
</dict></plist>
PLIST
codesign --force --keychain "$keychain" --sign "$identity" --timestamp --options runtime \
  --entitlements "$work/entitlements.plist" "$app"
codesign --verify --deep --strict --all-architectures "$app"
scripts/release/sign-macos.sh verify "$app/Contents/MacOS/$exec_name"

ditto -c -k --keepParent "$app" "$work/app.zip"
scripts/release/notarize-macos.sh "$work/app.zip" "$work/app.json"
xcrun stapler staple "$app"
xcrun stapler validate "$app"
spctl --assess --type execute --verbose=2 "$app"

ln -s /Applications "$work/disk/Applications"
dmg="$release/Cylinder-$version-macos-universal.dmg"
hdiutil create -volname Cylinder -srcfolder "$work/disk" -format UDZO "$dmg"
codesign --keychain "$keychain" --sign "$identity" --timestamp "$dmg"
scripts/release/notarize-macos.sh "$dmg" "$work/dmg.json"
xcrun stapler staple "$dmg"
codesign --verify --strict "$dmg"
xcrun stapler validate "$dmg"
spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
mount="$work/mount"
mkdir "$mount"
hdiutil attach -nobrowse -readonly -mountpoint "$mount" "$dmg"
trap 'hdiutil detach "$mount"' EXIT
test "$(readlink "$mount/Applications")" = /Applications
codesign --verify --deep --strict "$mount/Cylinder.app"
xcrun stapler validate "$mount/Cylinder.app"
