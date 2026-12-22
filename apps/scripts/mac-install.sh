#!/usr/bin/env bash
# Installs the Mac app that mac-build.sh made and starts it. It checks the bundle again, before and
# after copying, and keeps the app it replaces at apps/build/previous/.
#
#   apps/scripts/mac-install.sh [--dry-run] [--no-start] [--to <folder>]     (default /Applications)
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
# shellcheck source=signing.sh
. "$(dirname "${BASH_SOURCE[0]}")/signing.sh"

folder=/Applications
start=1
while [ $# -gt 0 ]; do
  case $1 in
    --dry-run) DRY_RUN=1 ;;
    --no-start) start= ;;
    --to)
      [ $# -gt 1 ] || die "--to needs a folder"
      folder=${2%/}
      shift
      ;;
    *) die "unknown option $1" ;;
  esac
  shift
done

app=$BUILD/ApproverMac.app
target="$folder/Cylinder Approver.app"
previous=${BUILD:?}/previous
[ -d "$folder" ] || die "no folder $folder"

bundle_id() { /usr/bin/plutil -extract CFBundleIdentifier raw "$1/Contents/Info.plist" 2>/dev/null || true; }
# The team of a signature, empty for an ad hoc one.
team() { codesign -dvv "$1" 2>&1 | sed -n 's/^TeamIdentifier=//p' | grep -v '^not set$' || true; }

if [ -z "$DRY_RUN" ]; then
  [ -d "$app" ] || die "no built app: run apps/scripts/mac-build.sh first"
  if [ -e "$target" ]; then
    case $(bundle_id "$target") in
      *.approver.mac) ;;
      *) die "$target is another app; it was left alone" ;;
    esac
  fi
fi
run "$APPS/scripts/check-bundle.sh" "$app"

# Keys belong to a team and a prefix, or to one ad hoc build.
if [ -d "$target" ] && [ -d "$app" ]; then
  if [ -z "$(team "$app")" ] || [ "$(team "$app")" != "$(team "$target")" ] ||
    [ "$(bundle_id "$app")" != "$(bundle_id "$target")" ]; then
    say "this build cannot read the keys of the installed one: pair again after the start"
  fi
fi

if pgrep -xq ApproverMac; then
  say "stop the running app"
  run pkill -x ApproverMac || true
  if [ -z "$DRY_RUN" ]; then
    for _ in 1 2 3 4 5 6 7 8 9 10; do
      pgrep -xq ApproverMac || break
      sleep 0.5
    done
    ! pgrep -xq ApproverMac || owner_step "quit the running Cylinder Approver"
  fi
fi

say "install to $folder"
if [ -d "$target" ]; then
  run rm -rf "${BUILD:?}/previous"
  run mkdir -p "$previous"
  run mv "$target" "$previous/ApproverMac.app"
fi
run ditto "$app" "$target"
run "$APPS/scripts/check-bundle.sh" "$target"
[ -z "$start" ] || run open "$target"
[ -n "$DRY_RUN" ] || say "installed $target"
