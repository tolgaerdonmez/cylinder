#!/usr/bin/env bash
# Submit release bytes, or resume a recorded submission for those exact bytes.
set -euo pipefail

archive=${1:?usage: notarize-macos.sh <zip-or-dmg> <evidence.json>}
evidence=${2:?missing evidence path}
notary_args=(--keychain-profile "${CYLINDER_NOTARY_PROFILE:?missing notary profile}")
if [[ -n "${CYLINDER_SIGN_KEYCHAIN:-}" ]]; then
  notary_args+=(--keychain "$CYLINDER_SIGN_KEYCHAIN")
fi
digest=$(shasum -a 256 "$archive" | awk '{print $1}')
if [[ -f "$evidence" ]]; then
  submission=$(jq -er --arg digest "$digest" 'select(.sha256 == $digest) | .id' "$evidence")
else
  response=$(xcrun notarytool submit "$archive" "${notary_args[@]}" --output-format json)
  submission=$(jq -er '.id' <<<"$response")
  jq --arg digest "$digest" --arg name "$(basename "$archive")" '. + {sha256:$digest, archive:$name}' <<<"$response" >"$evidence"
fi
result=$(xcrun notarytool wait "$submission" "${notary_args[@]}" --timeout 45m --output-format json)
jq --arg digest "$digest" --arg name "$(basename "$archive")" '. + {sha256:$digest, archive:$name}' <<<"$result" >"$evidence"
if ! jq -e '.status == "Accepted"' "$evidence" >/dev/null; then
  xcrun notarytool log "$submission" "${notary_args[@]}"
  exit 1
fi
printf 'Apple accepted %s (%s)\n' "$archive" "$submission"
