#!/usr/bin/env bash
# Runs the pretend hub for developing the approver apps and prints a pairing link.
#
#   apps/scripts/fake-hub.sh --scene two-pending
#   apps/scripts/fake-hub.sh --help
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

swift build --package-path "$PACKAGE" --product fake-hub --quiet >&2
exec "$(swift build --package-path "$PACKAGE" --product fake-hub --show-bin-path)/fake-hub" "$@"
