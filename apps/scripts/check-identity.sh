#!/usr/bin/env bash
# Fails when a file under apps/ that git would commit names who signs: a development team, a
# provisioning profile, a signing certificate, a value of the local signing file, or a word from
# CYLINDER_PRIVATE_WORDS (comma-separated) or, when that is unset, .private-words at the
# repository root (one per line, # for comments). It names file and line, never the word.
#
#   apps/scripts/check-identity.sh [--self-test]
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

# A setting with a literal value. `$(VARIABLE)`, `$variable` and an empty value are fine.
literal='[[:space:]]*[=:][[:space:]]*"?[^$"[:space:];/#\\]'
patterns=(
  "(^|[^A-Za-z_])(DEVELOPMENT_TEAM|DevelopmentTeam|teamID)$literal"
  "(PROVISIONING_PROFILE(_SPECIFIER)?|ProvisioningStyleProfile|provisioningProfiles)(\[[^]]*\])*$literal"
  "(^|[^A-Za-z_])(APPROVER_TEAM_ID|APPROVER_DEVICE_ID|APPROVER_NOTARY_PROFILE)$literal"
  # A certificate name ends with its team: "Apple Development: Name (TEAMID)".
  '\([A-Z0-9]{10}\)'
  # A keychain or app group with a literal team prefix.
  '(^|[^A-Za-z0-9])[A-Z0-9]{10}\.[a-z][a-z0-9-]*\.[a-z]'
)

private_words() {
  if [ -n "${CYLINDER_PRIVATE_WORDS+set}" ]; then
    printf '%s\n' "$CYLINDER_PRIVATE_WORDS" | tr ',' '\n'
  elif [ -f "$REPO/.private-words" ]; then
    cat "$REPO/.private-words"
  fi | sed -E 's/#.*$//; s/^[[:space:]]+//; s/[[:space:]]+$//' | sed '/^$/d'
}

# Reads NUL-separated paths. Prints findings, returns 1 when there are any.
scan() {
  local words=$1 bad=0 file pattern hits
  while IFS= read -r -d '' file; do
    [ -f "$file" ] || continue
    case $file in
      *.mobileprovision | *.provisionprofile | *.p12 | *.p8 | *.cer | */Signing.local.xcconfig)
        echo "$file: a signing file"
        bad=1
        ;;
    esac
    for pattern in "${patterns[@]}"; do
      # This script holds the planted lines of its self-test.
      case $file in */scripts/check-identity.sh) break ;; esac
      if hits=$(grep -nIE -- "$pattern" "$file" | cut -d: -f1 | tr '\n' ' ') && [ -n "$hits" ]; then
        echo "$file: line $hits: names a signing identity"
        bad=1
      fi
    done
    if [ -s "$words" ] && hits=$(grep -nIiF -f "$words" -- "$file" | cut -d: -f1 | tr '\n' ' ') && [ -n "$hits" ]; then
      echo "$file: line $hits: contains a private word"
      bad=1
    fi
  done
  return "$bad"
}

self_test() {
  local dir=$1 words=$1/words planted
  printf 'secretcorp\n' >"$words"
  # shellcheck disable=SC2016 # build variables, not the shell's
  printf 'DEVELOPMENT_TEAM = $(APPROVER_TEAM_ID)\nAPPROVER_TEAM_ID =\nDEVELOPMENT_TEAM: ""\nDEVELOPMENT_TEAM= \\\n' >"$dir/clean"
  printf '%s\0' "$dir/clean" | scan "$words" || die "self-test: a clean file was refused"
  for planted in 'DEVELOPMENT_TEAM = ABCDE12345' '    DEVELOPMENT_TEAM: ABCDE12345' \
    'DevelopmentTeam = ABCDE12345;' 'PROVISIONING_PROFILE_SPECIFIER = "My Profile"' \
    'APPROVER_TEAM_ID = ABCDE12345' 'CODE_SIGN_IDENTITY = Apple Development: A Name (ABCDE12345)' \
    '<string>ABCDE12345.com.example.approver</string>' '// built for SecretCorp'; do
    printf '%s\n' "$planted" >"$dir/planted"
    if printf '%s\0' "$dir/planted" | scan "$words" >/dev/null; then
      die "self-test: not found: $planted"
    fi
  done
}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

if [ "${1:-}" = --self-test ]; then
  self_test "$tmp"
  exit 0
fi

private_words >"$tmp/words"
[ -s "$tmp/words" ] || say "no private words configured (CYLINDER_PRIVATE_WORDS or .private-words)"
cd "$REPO"
# Tracked files and new ones that are not ignored.
git ls-files -z --cached --others --exclude-standard -- apps >"$tmp/files"
[ -s "$tmp/files" ] || die "no files found under apps/"
scan "$tmp/words" <"$tmp/files" || die "remove what is named above; it belongs in apps/Signing.local.xcconfig"
