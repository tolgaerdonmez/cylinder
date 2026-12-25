#!/usr/bin/env bash
# Run only with release credentials in a clean macOS build environment.
set -euo pipefail

version=${1:?usage: package-macos.sh <version> <unsigned-directory> <release-directory>}
unsigned=${2:?missing unsigned directory}
release=${3:?missing release directory}
test -n "${DEVELOPER_ID_P12:?}" -a -n "${DEVELOPER_ID_PASSWORD:?}"
test -n "${APPLE_NOTARY_KEY:?}" -a -n "${APPLE_NOTARY_KEY_ID:?}" -a -n "${APPLE_NOTARY_ISSUER:?}"
umask 077
work=$(mktemp -d)
export CYLINDER_SIGN_KEYCHAIN="$work/release.keychain-db"
export CYLINDER_NOTARY_PROFILE=cylinder-release
trap 'security list-keychains -d user -s "$HOME/Library/Keychains/login.keychain-db" 2>/dev/null || true; security delete-keychain "$CYLINDER_SIGN_KEYCHAIN" 2>/dev/null || true; rm -rf "$work"' EXIT
keychain_password=$(openssl rand -hex 32)
security create-keychain -p "$keychain_password" "$CYLINDER_SIGN_KEYCHAIN"
security unlock-keychain -p "$keychain_password" "$CYLINDER_SIGN_KEYCHAIN"
security set-keychain-settings -l -u -t 10800 "$CYLINDER_SIGN_KEYCHAIN"
# codesign only uses a signing identity whose keychain is on the user search list.
security list-keychains -d user -s "$CYLINDER_SIGN_KEYCHAIN" "$HOME/Library/Keychains/login.keychain-db"
printf '%s' "$DEVELOPER_ID_P12" | base64 --decode >"$work/identity.p12"
security import "$work/identity.p12" -k "$CYLINDER_SIGN_KEYCHAIN" -f pkcs12 \
  -P "$DEVELOPER_ID_PASSWORD" -T /usr/bin/codesign >/dev/null
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$keychain_password" \
  "$CYLINDER_SIGN_KEYCHAIN" >/dev/null
CYLINDER_SIGN_IDENTITY=$(security find-identity -v -p codesigning "$CYLINDER_SIGN_KEYCHAIN" |
  awk '/"Developer ID Application: .*\(5J34WDGQ2N\)"/ {print $2}')
test "${#CYLINDER_SIGN_IDENTITY}" = 40
export CYLINDER_SIGN_IDENTITY

printf '%s' "$APPLE_NOTARY_KEY" >"$work/notary.p8"
xcrun notarytool store-credentials "$CYLINDER_NOTARY_PROFILE" --keychain "$CYLINDER_SIGN_KEYCHAIN" \
  --key "$work/notary.p8" --key-id "$APPLE_NOTARY_KEY_ID" --issuer "$APPLE_NOTARY_ISSUER"
rm "$work/identity.p12" "$work/notary.p8"
unset DEVELOPER_ID_P12 DEVELOPER_ID_PASSWORD APPLE_NOTARY_KEY APPLE_NOTARY_KEY_ID APPLE_NOTARY_ISSUER
umask 022

mkdir "$release" "$work/packages"
for archive in "$unsigned"/intermediate-*.tar.gz; do
  tar -xzf "$archive" -C "$work/packages"
done
for package in "$work/packages/"*; do
  for binary in "$package"/cy*; do
    [[ -x "$binary" ]] || continue
    scripts/release/sign-macos.sh sign-cli "$binary"
  done
  name=$(basename "$package")
  ditto -c -k --keepParent "$package" "$work/$name.zip"
  scripts/release/notarize-macos.sh "$work/$name.zip" "$work/$name.json"
  tar -czf "$release/$name.tar.gz" -C "$work/packages" "$name"
done

scripts/release/build-app.sh "$version" "$work/app" "$release"
jq -s . "$work/"*.json "$work/app/"*.json >"$release/cylinder-notarization-$version.json"
