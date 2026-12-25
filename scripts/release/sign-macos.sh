#!/usr/bin/env bash
# Sign one CLI or verify each architecture of an already signed app or binary.
set -euo pipefail

team=5J34WDGQ2N
mode=${1:?usage: sign-macos.sh <sign-cli|verify> <Mach-O>}
binary=${2:?missing binary}
if [[ "$mode" == sign-cli ]]; then
  identity=${CYLINDER_SIGN_IDENTITY:?missing Developer ID Application identity}
  keychain=${CYLINDER_SIGN_KEYCHAIN:?missing signing keychain}
  # Apple's linker should produce only system dependencies on release runners.
  if otool -L "$binary" | tail -n +2 | awk '{print $1}' | grep -Ev '^(/usr/lib/|/System/Library/)'; then
    echo "Non-system release dependency in $binary" >&2
    exit 1
  fi
  codesign --force --keychain "$keychain" --sign "$identity" --timestamp --options runtime \
    --identifier "com.tolgaerdonmez.cylinder.$(basename "$binary")" "$binary"
elif [[ "$mode" != verify ]]; then
  echo "Unknown signing mode: $mode" >&2
  exit 2
fi

codesign --verify --strict --all-architectures "$binary"
architectures=$(lipo -archs "$binary")
read -r -a slices <<<"$architectures"
for arch in "${slices[@]}"; do
  info=$(codesign --display --verbose=4 --arch "$arch" "$binary" 2>&1)
  grep -Fx "TeamIdentifier=$team" <<<"$info"
  grep -E '^Authority=Developer ID Application: ' <<<"$info"
  grep -Eq '^Timestamp=.' <<<"$info"
  grep -Eq '^CodeDirectory .*flags=.*\(.*runtime.*\)' <<<"$info"
  entitlements=$(codesign --display --arch "$arch" --entitlements - "$binary" 2>/dev/null)
  if grep -Eq 'get-task-allow|allow-dyld-environment-variables|disable-library-validation|allow-unsigned-executable-memory|allow-jit|disable-executable-page-protection' <<<"$entitlements"; then
    echo "Forbidden release entitlement in $binary ($arch)" >&2
    exit 1
  fi
done
