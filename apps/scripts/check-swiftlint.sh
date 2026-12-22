#!/usr/bin/env bash
# SwiftLint over the code that ships, with the few rules of apps/.swiftlint.yml.
#
#   apps/scripts/check-swiftlint.sh [--self-test]
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

lint() {
  local tool=(swiftlint)
  command -v swiftlint >/dev/null || tool=(nix shell --inputs-from "$REPO" nixpkgs#swiftlint -c swiftlint)
  "${tool[@]}" lint --strict --quiet --no-cache --config .swiftlint.yml .
}

if [ "${1:-}" = --self-test ]; then
  tmp=$(mktemp -d)
  trap 'rm -rf "${tmp:?}"' EXIT
  cp "$APPS/.swiftlint.yml" "$tmp/"
  mkdir -p "$tmp/Sources/ApprovalProtocol" "$tmp/CylinderApproverKit/Tests"
  cat >"$tmp/Sources/ApprovalProtocol/Bad.swift" <<'SWIFT'
import Foundation
let port = Int("1")!
// swiftlint:disable:next force_try
let text = try! String(contentsOfFile: "x", encoding: .utf8)
let now = Date.now
SWIFT
  cp "$tmp/Sources/ApprovalProtocol/Bad.swift" "$tmp/CylinderApproverKit/Tests/Fine.swift"
  if found=$(cd "$tmp" && lint 2>/dev/null); then die "self-test: bad code was accepted"; fi
  for rule in force_unwrapping disable_with_reason pure_protocol; do
    grep -q "Bad.swift.*($rule)" <<<"$found" || die "self-test: $rule was not reported"
  done
  ! grep -q "Fine.swift" <<<"$found" || die "self-test: a test file was reported"
  exit 0
fi

cd "$APPS"
lint
