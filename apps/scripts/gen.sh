#!/usr/bin/env bash
# Generates apps/CylinderApprover.xcodeproj from project.yml with XcodeGen from PATH or Nix.
# Run it after a source file was added, moved or removed in an app target, and after a
# change of Signing.local.xcconfig. APPROVER_PUSH=YES or NO in the environment wins over that file, for
# a build that passes the same to xcodebuild.
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

case ${APPROVER_PUSH:-$(config APPROVER_PUSH NO)} in
  YES) export APPROVER_PUSH_ENABLED=true ;;
  *) export APPROVER_PUSH_ENABLED=false ;;
esac
tool=(xcodegen)
command -v xcodegen >/dev/null || tool=(nix_tool xcodegen)
"${tool[@]}" generate --quiet --spec "$APPS/project.yml" --project "$APPS"
say "generated ${PROJECT#"$REPO"/}"
